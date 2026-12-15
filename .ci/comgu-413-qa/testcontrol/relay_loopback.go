package main

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"errors"
	"fmt"
	"io"
	"log"
	"math/big"
	"net"
	"net/http"
	"net/netip"
	"sync/atomic"
	"time"

	"tailscale.com/derp/derpserver"
	"tailscale.com/net/stun"
	"tailscale.com/tailcfg"
	"tailscale.com/types/key"
)

const loopback="127.0.0.1"
const localBind=loopback+":0"
const fixtureRegion=901

type relay struct {
	d *derpserver.Server
	server *http.Server
	tcp net.Listener
	udp *net.UDPConn
	derpMap *tailcfg.DERPMap
	alive atomic.Bool
	stunDone chan struct{}
}

func localLeaf(now time.Time) (tls.Certificate,error) {
	key,err:=ecdsa.GenerateKey(elliptic.P256(),rand.Reader)
	if err!=nil { return tls.Certificate{},err }
	limit:=new(big.Int).Sub(new(big.Int).Lsh(big.NewInt(1),128),big.NewInt(1))
	serial,err:=rand.Int(rand.Reader,limit)
	if err!=nil { return tls.Certificate{},err }
	serial.Add(serial,big.NewInt(1))
	x:=&x509.Certificate{
		SerialNumber:serial,NotBefore:now.Add(-time.Minute),NotAfter:now.Add(20*time.Minute),
		IPAddresses:[]net.IP{net.IPv4(127,0,0,1)},KeyUsage:x509.KeyUsageDigitalSignature,
		ExtKeyUsage:[]x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},BasicConstraintsValid:true,
	}
	der,err:=x509.CreateCertificate(rand.Reader,x,x,&key.PublicKey,key)
	if err!=nil { return tls.Certificate{},err }
	return tls.Certificate{Certificate:[][]byte{der},PrivateKey:key},nil
}

func startRelay() (*relay,error) {
	leaf,err:=localLeaf(time.Now())
	if err!=nil { return nil,err }
	tcp,err:=net.Listen("tcp4",localBind)
	if err!=nil { return nil,err }
	udp,err:=net.ListenUDP("udp4",&net.UDPAddr{IP:net.IPv4(127,0,0,1)})
	if err!=nil { tcp.Close(); return nil,err }
	tcpAddr:=tcp.Addr().(*net.TCPAddr)
	udpAddr:=udp.LocalAddr().(*net.UDPAddr)
	if tcpAddr.IP.String()!=loopback || udpAddr.IP.String()!=loopback {
		tcp.Close();udp.Close();return nil,errors.New("fixture binding mismatch")
	}
	d:=derpserver.New(key.NewNode(),func(string,...any){})
	r:=&relay{d:d,tcp:tcp,udp:udp,stunDone:make(chan struct{})}
	cert:=sha256.Sum256(leaf.Certificate[0])
	r.derpMap=&tailcfg.DERPMap{
		OmitDefaultRegions:true,Regions:map[tailcfg.DERPRegionID]*tailcfg.DERPRegion{
			fixtureRegion:{RegionID:fixtureRegion,RegionCode:"comgu-fixture",Nodes:[]*tailcfg.DERPNode{
				{Name:"comgu-fixture",RegionID:fixtureRegion,HostName:loopback,IPv4:loopback,IPv6:"none",
				 STUNPort:udpAddr.Port,DERPPort:tcpAddr.Port,STUNTestIP:loopback,CertName:fmt.Sprintf("sha256-raw:%x",cert)},
			}},
		},
	}
	h:=derpserver.Handler(d)
	mux:=http.NewServeMux()
	mux.Handle("/derp",h)
	mux.Handle("/derp/probe",h)
	mux.Handle("/derp/latency-check",h)
	r.server=&http.Server{Handler:mux,ReadHeaderTimeout:5*time.Second,MaxHeaderBytes:32<<10,ErrorLog:log.New(io.Discard,"",0)}
	conf:=&tls.Config{Certificates:[]tls.Certificate{leaf},MinVersion:tls.VersionTLS12,NextProtos:[]string{"http/1.1"}}
	r.alive.Store(true)
	go func(){_=r.server.Serve(tls.NewListener(tcp,conf));r.alive.Store(false)}()
	go r.stunLoop()
	return r,nil
}

func (r *relay) stunLoop(){
	defer close(r.stunDone)
	var b [2048]byte
	for {
		n,src,err:=r.udp.ReadFromUDPAddrPort(b[:])
		if err!=nil { return }
		src=netip.AddrPortFrom(src.Addr().Unmap(),src.Port())
		if !src.Addr().Is4() || !src.Addr().IsLoopback() || !stun.Is(b[:n]) { continue }
		tx,err:=stun.ParseBindingRequest(b[:n])
		if err!=nil { continue }
		_,_=r.udp.WriteToUDPAddrPort(stun.Response(tx,src),src)
	}
}

func (r *relay) close(){
	_=r.server.Close()
	_=r.tcp.Close()
	_=r.udp.Close()
	<-r.stunDone
	_=r.d.Close()
}
