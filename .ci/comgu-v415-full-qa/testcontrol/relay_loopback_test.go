package main

import (
	"context"
	"crypto/tls"
	"net"
	"strings"
	"testing"
	"time"

	"tailscale.com/net/stun"
	"tailscale.com/net/tlsdial"
)

func TestHermeticRelayAndStrictPin(t *testing.T){
	r,err:=startRelay()
	if err!=nil { t.Fatal("could not start local relay") }
	defer r.close()
	node:=r.derpMap.Regions[fixtureRegion].Nodes[0]
	pin,ok:=strings.CutPrefix(node.CertName,"sha256-raw:")
	if !r.derpMap.OmitDefaultRegions || len(r.derpMap.Regions)!=1 || len(r.derpMap.Regions[fixtureRegion].Nodes)!=1 ||
		node.HostName!=loopback || node.IPv4!=loopback || node.IPv6!="none" || node.STUNTestIP!=loopback ||
		node.InsecureForTests || !ok || len(pin)!=64 || node.DERPPort!=r.tcp.Addr().(*net.TCPAddr).Port ||
		node.STUNPort!=r.udp.LocalAddr().(*net.UDPAddr).Port {
		t.Fatal("not a pinned hermetic endpoint")
	}
	dial:=func(hash string)error{
		ctx,cancel:=context.WithTimeout(context.Background(),3*time.Second)
		defer cancel()
		c:=&tls.Config{MinVersion:tls.VersionTLS12,ServerName:loopback}
		tlsdial.SetConfigExpectedCertHash(c,hash)
		d:=tls.Dialer{Config:c}
		conn,err:=d.DialContext(ctx,"tcp4",r.tcp.Addr().String())
		if conn!=nil { _=conn.Close() }
		return err
	}
	if err:=dial(pin);err!=nil { t.Fatal("relay rejected exact leaf") }
	wrong:="0"+pin[1:]
	if wrong==pin { wrong="1"+pin[1:] }
	if err:=dial(wrong);err==nil || !strings.Contains(err.Error(),"cert hash") { t.Fatal("wrong leaf not rejected by pin") }
	c,err:=net.DialUDP("udp4",nil,r.udp.LocalAddr().(*net.UDPAddr))
	if err!=nil { t.Fatal("could not reach local STUN") }
	defer c.Close()
	_=c.SetDeadline(time.Now().Add(3*time.Second))
	tx:=stun.NewTxID()
	if _,err:=c.Write(stun.Request(tx));err!=nil { t.Fatal("STUN write failed") }
	b:=make([]byte,2048)
	n,err:=c.Read(b)
	if err!=nil { t.Fatal("STUN response absent") }
	got,addr,err:=stun.ParseResponse(b[:n])
	if err!=nil || got!=tx || addr.Addr().String()!=loopback { t.Fatal("wrong STUN response") }
	r.close()
	if err:=dial(pin);err==nil { t.Fatal("relay TLS listener still open") }
}
