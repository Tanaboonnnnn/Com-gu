//go:build !windows

package main

import "net/http"

func officialClient() func(*http.Request) (*http.Response, error) {
	return func(*http.Request) (*http.Response, error) { return nil, errUnavailable }
}
