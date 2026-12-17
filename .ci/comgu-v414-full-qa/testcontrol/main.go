// Local fixture only; official unmodified Windows Tailscale MSI.
package main

import (
	"encoding/json"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"os"
	"runtime"
	"sync/atomic"
	"time"

	"tailscale.com/tailcfg"
	"tailscale.com/tailcfg/nodecap"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/key"
)

const fixtureDomain = "comgu-fixture-invalid.ts.net"
const fixtureDNS = "comgu-native-fixture." + fixtureDomain + "."

func run(name string) int {
	relay, err := startRelay()
	if err != nil { return 3 }
	defer relay.close()
	l, err := net.Listen("tcp4", localBind)
	if err != nil { return 4 }
	defer l.Close()
	if l.Addr().(*net.TCPAddr).IP.String() != loopback { return 4 }
	url := "http://" + l.Addr().String()
	caps := tailcfg.NodeCapMap{
		nodecap.HTTPS: nil, nodecap.Funnel: nil,
		nodecap.FunnelPorts + "?ports=443%2C8443%2C10000": nil,
	}
	control := &testcontrol.Server{
		ExplicitBaseURL:url, MagicDNSDomain:fixtureDomain, DERPMap:relay.derpMap,
		DefaultNodeCapabilities:&caps, DNSConfig:&tailcfg.DNSConfig{}, Logf:func(string,...any){},
	}
	var gotMap atomic.Bool
	control.SetOnMapRequest(func(key.NodePublic) { gotMap.Store(true) })
	mux := http.NewServeMux()
	mux.HandleFunc("GET /fixture-ready", func(w http.ResponseWriter, req *http.Request) {
		if !relay.alive.Load() { w.WriteHeader(503); return }
		w.Header().Set("Content-Type","text/plain")
		fmt.Fprint(w,"comgu-testcontrol")
	})
	mux.HandleFunc("GET /fixture-phase", func(w http.ResponseWriter, req *http.Request) {
		nodes := control.AllNodes()
		state := "no-node"
		switch {
		case len(nodes)==0:
		case len(nodes)!=1 || nodes[0].Name!=fixtureDNS || !nodes[0].MachineAuthorized: state="wrong-node"
		case !gotMap.Load(): state="registered-no-map"
		case !relay.d.IsClientConnectedForTest(nodes[0].Key): state="mapped-no-relay"
		default: state="relay-bound"
		}
		w.Header().Set("Content-Type","text/plain")
		w.Header().Set("Cache-Control","no-store")
		fmt.Fprint(w,state)
	})
	mux.Handle("/",control)
	b, _ := json.Marshal(map[string]string{"control":url})
	f, err := os.OpenFile(name+".tmp",os.O_WRONLY|os.O_CREATE|os.O_EXCL,0600)
	if err != nil { return 5 }
	_, writeErr := f.Write(b)
	closeErr := f.Close()
	if writeErr!=nil || closeErr!=nil || os.Rename(name+".tmp",name)!=nil { return 5 }
	s := &http.Server{Handler:mux,ReadHeaderTimeout:5*time.Second,MaxHeaderBytes:32<<10,ErrorLog:log.New(io.Discard,"",0)}
	if s.Serve(l)!=nil { return 6 }
	return 0
}

func main() {
	if len(os.Args)!=2 || runtime.GOOS!="windows" || (runtime.GOARCH!="amd64" && runtime.GOARCH!="arm64") {
		os.Exit(2)
	}
	log.SetOutput(io.Discard)
	if status:=run(os.Args[1]);status!=0 { os.Exit(status) }
}
