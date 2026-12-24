package main

import (
	"context"
	"net"
	"net/http"
	"time"

	"tailscale.com/client/local"
	"tailscale.com/paths"
	"tailscale.com/safesocket"
)

func officialClient() func(*http.Request) (*http.Response, error) {
	// This is the official Windows pipe client, run as the invoking user's
	// identity. Supply only the stock path so the SDK's default development
	// socket fallback is never attempted, even when the stock service is absent.
	raw := &http.Transport{
		DialContext: func(ctx context.Context, network, address string) (net.Conn, error) {
			if network != "tcp" || address != localHost+":80" {
				return nil, errUnavailable
			}
			return safesocket.ConnectContext(ctx, paths.DefaultTailscaledSocket())
		},
		DisableCompression:     true,
		DisableKeepAlives:      true,
		MaxResponseHeaderBytes: 16 * 1024,
		ResponseHeaderTimeout:  4 * time.Second,
	}
	client := &local.Client{Transport: &fixedTransport{call: raw}, UseSocketOnly: true}
	return client.DoLocalRequest
}
