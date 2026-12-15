// Local fixture only. The Windows daemon is the official, unmodified MSI build.
package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"os"
	"time"

	"tailscale.com/tailcfg"
	"tailscale.com/tstest/integration/testcontrol"
)

func main() {
	if len(os.Args) != 2 {
		os.Exit(2)
	}
	l, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		os.Exit(3)
	}
	base := "http://" + l.Addr().String()
	caps := tailcfg.NodeCapMap{
		"https":  nil,
		"funnel": nil,
		"https://tailscale.com/cap/funnel-ports?ports=443%2C8443%2C10000": nil,
	}
	control := &testcontrol.Server{
		ExplicitBaseURL: base, MagicDNSDomain: "comgu-fixture-invalid.ts.net",
		DERPMap: &tailcfg.DERPMap{}, DefaultNodeCapabilities: &caps,
		// No certificate domains: no test should mint a certificate or use a real relay.
		DNSConfig: &tailcfg.DNSConfig{},
		Logf:      func(string, ...any) {},
	}
	mux := http.NewServeMux()
	mux.HandleFunc("GET /fixture-ready", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "text/plain")
		fmt.Fprint(w, "comgu-testcontrol")
	})
	mux.Handle("/", control)
	// This publication is a private loopback address, not a login URL or key.
	b, _ := json.Marshal(map[string]string{"control": base})
	f, err := os.OpenFile(os.Args[1]+".tmp", os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
	if err != nil {
		os.Exit(4)
	}
	if _, err = f.ReadFrom(bytes.NewReader(b)); err != nil {
		os.Exit(5)
	}
	if f.Close() != nil || os.Rename(os.Args[1]+".tmp", os.Args[1]) != nil {
		os.Exit(5)
	}
	s := &http.Server{Handler: mux, ReadHeaderTimeout: 5 * time.Second, MaxHeaderBytes: 32 << 10}
	if s.Serve(l) != nil {
		os.Exit(6)
	}
}
