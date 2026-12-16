package main

import (
	"context"
	"errors"
	"io"
	"os"
	"time"
)

const operationDeadline = 4 * time.Second

// The caller also bounds the child lifetime. A direct invocation with incomplete
// stdin still fails closed rather than opening a daemon connection.
func readInput(ctx context.Context, r io.Reader) ([]byte, error) {
	type result struct {
		data []byte
		err  error
	}
	ready := make(chan result, 1)
	go func() {
		data, err := io.ReadAll(io.LimitReader(r, maxFrameBytes+1))
		ready <- result{data, err}
	}()
	select {
	case <-ctx.Done():
		return nil, errUnavailable
	case value := <-ready:
		if value.err != nil || len(value.data) > maxFrameBytes {
			return nil, errInvalid
		}
		return value.data, nil
	}
}

func run() int {
	if len(os.Args) != 2 || (os.Args[1] != "read" && os.Args[1] != "cas") {
		return 2
	}
	ctx, cancel := context.WithTimeout(context.Background(), operationDeadline)
	defer cancel()
	input, err := readInput(ctx, os.Stdin)
	if err != nil {
		if errors.Is(err, errInvalid) {
			return 2
		}
		return 5
	}
	result, err := exchange(ctx, os.Args[1], input, officialClient())
	switch {
	case errors.Is(err, errInvalid):
		return 2
	case errors.Is(err, errRefused):
		return 3
	case errors.Is(err, errStale):
		return 4
	case err != nil:
		return 5
	}
	if len(result) != 0 {
		n, err := os.Stdout.Write(result)
		if err != nil || n != len(result) {
			return 5
		}
	}
	return 0
}

func main() { os.Exit(run()) }
