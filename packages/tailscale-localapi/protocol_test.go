package main

import (
	"bytes"
	"context"
	"crypto/sha256"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"sync"
	"testing"
)

const expectedURL = "http://local-tailscaled.sock/localapi/v0/serve-config"

func hash(body string) string        { return fmt.Sprintf("%x", sha256.Sum256([]byte(body))) }
func framed(tag, body string) []byte { return []byte(tag + "\n" + body) }

func reply(code int, body string, etags ...string) *http.Response {
	return &http.Response{StatusCode: code, Header: http.Header{"Etag": etags}, Body: io.NopCloser(strings.NewReader(body))}
}

func TestReadExactBytesOnFixedRoute(t *testing.T) {
	for _, body := range []string{"null", "{\n \"Future\": {\"value\": 42} }", "{\"ป้าย\":true}"} {
		got, err := exchange(context.Background(), "read", nil, func(req *http.Request) (*http.Response, error) {
			if req.URL.String() != expectedURL || req.Method != "GET" || req.Body != nil || len(req.Header) != 0 {
				t.Fatal("not a fixed, header-free read frame")
			}
			return reply(200, body, hash(body)), nil
		})
		if err != nil || !bytes.Equal(got, framed(hash(body), body)) {
			t.Fatalf("snapshot did not retain exact bytes: %v", err)
		}
	}
}

func TestReadRequiresSingleExactHashAndValidBoundedObject(t *testing.T) {
	for _, tt := range []struct {
		body string
		tags []string
	}{
		{"{}", nil}, {"{}", []string{""}}, {"{}", []string{hash("{}"), hash("{}")}},
		{"{}", []string{"W/\"x\""}}, {"{}", []string{hash("null")}},
		{"[1]", []string{hash("[1]")}}, {"{", []string{hash("{")}},
		{string([]byte{'{', '"', 0xff, '"', ':', '0', '}'}), []string{hash(string([]byte{'{', '"', 0xff, '"', ':', '0', '}'}))}},
		{strings.Repeat(" ", maxConfigBytes) + "{}", []string{"ignored"}},
	} {
		out, err := exchange(context.Background(), "read", nil, func(*http.Request) (*http.Response, error) { return reply(200, tt.body, tt.tags...), nil })
		if err == nil || out != nil {
			t.Fatal("admitted an unsupported snapshot")
		}
	}
}

func TestCASRequiresTagAndObjectBeforeDispatch(t *testing.T) {
	for _, input := range [][]byte{
		nil, []byte("{}"), framed("", "{}"), framed("*", "{}"), framed(hash("{}")+"\r", "{}"),
		framed(hash("{}"), "null"), framed(hash("{}"), "[]"), framed(hash("{}"), "{}\n{}"),
		framed(hash("{}"), strings.Repeat("é", maxConfigBytes/2)+"{}"),
	} {
		n := 0
		out, err := exchange(context.Background(), "cas", input, func(*http.Request) (*http.Response, error) { n++; return reply(200, ""), nil })
		if n != 0 || out != nil || err == nil {
			t.Fatal("invalid write reached the local transport")
		}
	}
}

func TestCASCarriesOriginalTagAndExactBodyOnce(t *testing.T) {
	snapshot := "{\"Web\":{\"some-sibling\":true}}"
	next := "{\n\"Web\":{\"some-sibling\":true},\"Other\":42\n}"
	n := 0
	out, err := exchange(context.Background(), "cas", framed(hash(snapshot), next), func(r *http.Request) (*http.Response, error) {
		n++
		b, e := io.ReadAll(r.Body)
		if e != nil || string(b) != next || r.URL.String() != expectedURL || r.Method != "POST" || r.Header.Get("If-Match") != hash(snapshot) ||
			r.Header.Get("Content-Type") != "application/json" || r.Header.Get("Authorization") != "" || r.Header.Get("Cookie") != "" {
			t.Fatal("CAS input changed")
		}
		return reply(200, ""), nil
	})
	if err != nil || len(out) != 0 || n != 1 {
		t.Fatalf("one exact CAS required; invoked %d: %v", n, err)
	}
}

func TestStaleRefusedRedirectAndInterruptedRequestsNeverRetryOrLeak(t *testing.T) {
	for _, code := range []int{302, 401, 403, 412, 500, 0} {
		n := 0
		out, err := exchange(context.Background(), "cas", framed(hash("{}"), "{}"), func(*http.Request) (*http.Response, error) {
			n++
			if code == 0 {
				return nil, errors.New("private fixture diagnostic")
			}
			return reply(code, "private fixture diagnostic"), nil
		})
		if n != 1 || out != nil || err == nil || strings.Contains(err.Error(), "fixture") {
			t.Fatal("retry or diagnostics leak")
		}
	}
}

func TestOnlyTwoOperationsAndNoReadPayload(t *testing.T) {
	for _, op := range []string{"status", "http", "read", ""} {
		out, err := exchange(context.Background(), op, []byte("unsafe input"), func(*http.Request) (*http.Response, error) {
			t.Fatal("unexpected transport call")
			return nil, nil
		})
		if out != nil || err == nil {
			t.Fatal("unsupported operation")
		}
	}
}

func TestPrivateHTTPCASFixturePreservesSiblingOnReal412(t *testing.T) {
	before := "{\"Web\":{\"sibling\":{\"Proxy\":\"loopback fixture\"}}}"
	next := "{\"Web\":{\"sibling\":{\"Proxy\":\"loopback fixture\"},\"owned\":true}}"
	n := 0
	state := before
	var mu sync.Mutex
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		defer mu.Unlock()
		if r.URL.Path != "/localapi/v0/serve-config" || r.Host != "local-tailscaled.sock" {
			t.Error("wrong request target")
			w.WriteHeader(404)
			return
		}
		switch r.Method {
		case "GET":
			w.Header().Set("ETag", hash(state))
			fmt.Fprint(w, state)
		case "POST":
			n++
			if r.Header.Get("If-Match") != hash(state) {
				w.WriteHeader(412)
				return
			}
			got, err := io.ReadAll(r.Body)
			if err != nil {
				t.Error(err)
				w.WriteHeader(400)
				return
			}
			state = string(got)
			w.WriteHeader(200)
		default:
			t.Error("unexpected method")
			w.WriteHeader(405)
		}
	}))
	defer server.Close()
	endpoint, _ := url.Parse(server.URL)
	send := func(r *http.Request) (*http.Response, error) {
		adjusted := r.Clone(r.Context())
		adjusted.URL.Host = endpoint.Host
		adjusted.Host = "local-tailscaled.sock"
		return server.Client().Do(adjusted)
	}
	got, err := exchange(context.Background(), "read", nil, send)
	if err != nil || !bytes.Equal(got, framed(hash(before), before)) {
		t.Fatal("exact read missing")
	}
	if _, err = exchange(context.Background(), "cas", framed(hash(before), next), send); err != nil {
		t.Fatal("authoritative CAS failed")
	}
	if _, err = exchange(context.Background(), "cas", framed(hash(before), before), send); err == nil {
		t.Fatal("stale input accepted")
	}
	mu.Lock()
	defer mu.Unlock()
	if state != next || n != 2 {
		t.Fatal("sibling changed or mutation repeated")
	}
}

type fixtureTransport func(*http.Request) (*http.Response, error)

func (f fixtureTransport) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func TestFixedSDKTransportNeverFollowsRedirectOrChangesEndpoint(t *testing.T) {
	n := 0
	transport := &fixedTransport{call: fixtureTransport(func(*http.Request) (*http.Response, error) {
		n++
		r := reply(302, "")
		r.Header.Set("Location", "http://local-tailscaled.sock/localapi/v0/status")
		return r, nil
	})}
	client := &http.Client{Transport: transport}
	if r, e := client.Get(serveURL); e == nil || r != nil || n != 1 {
		t.Fatal("redirect not stopped at the transport")
	}
	if r, e := client.Get(serveURL); e == nil || r != nil || n != 1 {
		t.Fatal("second operation reached the transport")
	}
	outside := &fixedTransport{call: fixtureTransport(func(*http.Request) (*http.Response, error) {
		t.Fatal("unexpected destination")
		return nil, nil
	})}
	client = &http.Client{Transport: outside}
	if _, err := client.Get("http://local-tailscaled.sock/localapi/v0/status"); err == nil {
		t.Fatal("another LocalAPI endpoint was permitted")
	}
	if _, err := client.Get("https://example.invalid/"); err == nil {
		t.Fatal("another origin was permitted")
	}
}

func TestReadRejectsContentEncodingAndIncompleteBody(t *testing.T) {
	for _, encoding := range [][]string{{"gzip"}, {"identity", "identity"}} {
		out, err := exchange(context.Background(), "read", nil, func(*http.Request) (*http.Response, error) {
			r := reply(200, "{}", hash("{}"))
			r.Header["Content-Encoding"] = encoding
			return r, nil
		})
		if out != nil || err == nil {
			t.Fatal("encoded response was accepted")
		}
	}
	out, err := exchange(context.Background(), "read", nil, func(*http.Request) (*http.Response, error) {
		r := reply(200, "{}", hash("{}"))
		r.Body = io.NopCloser(io.MultiReader(strings.NewReader("{}"), brokenBody{}))
		return r, nil
	})
	if out != nil || err == nil {
		t.Fatal("incomplete HTTP reply was accepted")
	}
}

type brokenBody struct{}

func (brokenBody) Read([]byte) (int, error) { return 0, io.ErrUnexpectedEOF }
