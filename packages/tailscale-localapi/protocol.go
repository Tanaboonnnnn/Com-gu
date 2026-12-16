package main

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"sync/atomic"
	"unicode/utf8"
)

const (
	localHost      = "local-tailscaled.sock"
	serveURL       = "http://" + localHost + "/localapi/v0/serve-config"
	maxConfigBytes = 1 << 20
	etagBytes      = sha256.Size * 2
	maxFrameBytes  = etagBytes + 1 + maxConfigBytes
)

var (
	errInvalid     = errors.New("invalid LocalAPI request")
	errRefused     = errors.New("LocalAPI refused")
	errStale       = errors.New("stale LocalAPI snapshot")
	errUnavailable = errors.New("LocalAPI unavailable")
)

func validETag(s string) bool {
	if len(s) != etagBytes {
		return false
	}
	for _, c := range s {
		if !(c >= '0' && c <= '9' || c >= 'a' && c <= 'f') {
			return false
		}
	}
	return true
}

func isConfig(body []byte, allowNull bool) bool {
	if len(body) > maxConfigBytes || !utf8.Valid(body) || !json.Valid(body) {
		return false
	}
	trimmed := bytes.TrimSpace(body)
	return len(trimmed) > 0 && (trimmed[0] == '{' || (allowNull && bytes.Equal(trimmed, []byte("null"))))
}

// Exactly one request even if an implementation of http.Client asks its
// transport to follow a redirect. No other LocalAPI endpoints are exposed.
type fixedTransport struct {
	call http.RoundTripper
	used atomic.Bool
}

func (t *fixedTransport) RoundTrip(req *http.Request) (*http.Response, error) {
	if req.URL == nil || req.URL.String() != serveURL ||
		(req.Method != http.MethodGet && req.Method != http.MethodPost) || t.used.Swap(true) {
		return nil, errUnavailable
	}
	result, err := t.call.RoundTrip(req)
	if err != nil || result == nil {
		return nil, errUnavailable
	}
	if result.StatusCode >= 300 && result.StatusCode < 400 {
		if result.Body != nil {
			_ = result.Body.Close()
		}
		return nil, errUnavailable
	}
	return result, nil
}

// Both frames use the exact daemon representation. Do not round-trip the
// snapshot through ipn.ServeConfig: writing it later could lose other fields,
// and validating the daemon ETag requires the unmodified GET body.
func exchange(ctx context.Context, op string, input []byte, call func(*http.Request) (*http.Response, error)) ([]byte, error) {
	if ctx.Err() != nil || call == nil {
		return nil, errUnavailable
	}
	method := http.MethodGet
	var body io.Reader
	var etag string
	switch op {
	case "read":
		if len(input) != 0 {
			return nil, errInvalid
		}
	case "cas":
		if len(input) <= etagBytes || len(input) > maxFrameBytes || input[etagBytes] != '\n' {
			return nil, errInvalid
		}
		etag = string(input[:etagBytes])
		if !validETag(etag) || !isConfig(input[etagBytes+1:], false) {
			return nil, errInvalid
		}
		method = http.MethodPost
		body = bytes.NewReader(input[etagBytes+1:])
	default:
		return nil, errInvalid
	}
	req, err := http.NewRequestWithContext(ctx, method, serveURL, body)
	if err != nil {
		return nil, errUnavailable
	}
	if method == http.MethodPost {
		// An absent If-Match would mean unconditional replacement at the daemon.
		req.Header.Set("If-Match", etag)
		req.Header.Set("Content-Type", "application/json")
	}
	res, err := call(req)
	if err != nil || res == nil || res.Body == nil {
		return nil, errUnavailable
	}
	defer res.Body.Close()
	switch res.StatusCode {
	case http.StatusUnauthorized, http.StatusForbidden:
		return nil, errRefused
	case http.StatusPreconditionFailed:
		if op == "cas" {
			return nil, errStale
		}
		return nil, errUnavailable
	case http.StatusOK:
	default:
		return nil, errUnavailable
	}
	if op == "cas" {
		ack, err := io.ReadAll(io.LimitReader(res.Body, 1))
		if err != nil || len(ack) != 0 || ctx.Err() != nil {
			return nil, errUnavailable
		}
		return nil, nil
	}

	tags := res.Header.Values("Etag")
	encoding := res.Header.Values("Content-Encoding")
	if len(tags) != 1 || !validETag(tags[0]) || len(encoding) > 1 ||
		(len(encoding) == 1 && encoding[0] != "identity") {
		return nil, errUnavailable
	}
	payload, err := io.ReadAll(io.LimitReader(res.Body, maxConfigBytes+1))
	if err != nil || ctx.Err() != nil || !isConfig(payload, true) {
		return nil, errUnavailable
	}
	digest := sha256.Sum256(payload)
	if hex.EncodeToString(digest[:]) != tags[0] {
		return nil, errUnavailable
	}
	header := []byte(tags[0] + "\n")
	return append(header, payload...), nil
}
