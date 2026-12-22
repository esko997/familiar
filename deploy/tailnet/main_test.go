package main

import (
	"context"
	"io"
	"net"
	"testing"
	"time"
)

func TestForward(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go func() {
		c, err := ln.Accept()
		if err != nil {
			return
		}
		defer c.Close()
		b := make([]byte, 4)
		if _, err := io.ReadFull(c, b); err == nil {
			c.Write(b)
		}
	}()
	a, b := net.Pipe()
	defer a.Close()
	a.SetDeadline(time.Now().Add(2 * time.Second))
	go forward(b, ln.Addr().String())
	if _, err = a.Write([]byte("test")); err != nil {
		t.Fatal(err)
	}
	data := make([]byte, 4)
	if _, err = io.ReadFull(a, data); err != nil || string(data) != "test" {
		t.Fatal("round trip failed")
	}
}
func TestEmptyAllowlist(t *testing.T) {
	t.Setenv("FAMILIAR_STATE", t.TempDir())
	t.Setenv("FAMILIAR_PEERS", "")
	t.Setenv("FAMILIAR_NAME", "test")
	t.Setenv("FAMILIAR_TARGET", "192.168.1.2:18787")
	if run(context.Background()) == nil {
		t.Fatal("empty allowlist")
	}
}
