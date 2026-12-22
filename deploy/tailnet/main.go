// A single TCP listener on the tailnet. The phone still authenticates the
// original Familiar TLS certificate and uses its existing device token.
package main

import (
	"context"
	"fmt"
	"io"
	"log"
	"net"
	"net/netip"
	"os"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	"tailscale.com/client/local"
	"tailscale.com/tsnet"
)

func forward(in net.Conn, backend string) {
	defer in.Close()
	out, err := net.DialTimeout("tcp", backend, 5*time.Second)
	if err != nil {
		return
	}
	defer out.Close()
	deadline := time.Now().Add(10 * time.Minute)
	in.SetDeadline(deadline)
	out.SetDeadline(deadline)
	done := make(chan struct{}, 2)
	pump := func(dst, src net.Conn) {
		_, _ = io.Copy(dst, src)
		if c, ok := dst.(interface{ CloseWrite() error }); ok {
			_ = c.CloseWrite()
		}
		done <- struct{}{}
	}
	go pump(in, out)
	go pump(out, in)
	<-done
	select {
	case <-done:
	case <-time.After(5 * time.Second):
	}
}

func allowed(ctx context.Context, lc *local.Client, remote string, peers []string) bool {
	ctx, cancel := context.WithTimeout(ctx, 3*time.Second)
	defer cancel()
	peer, err := lc.WhoIs(ctx, remote)
	if err != nil || peer == nil || peer.Node == nil {
		return false
	}
	for _, id := range peers {
		if id != "" && string(peer.Node.StableID) == id {
			return true
		}
	}
	return false
}

func run(ctx context.Context) error {
	backend, err := netip.ParseAddrPort(os.Getenv("FAMILIAR_TARGET"))
	peers := strings.Fields(os.Getenv("FAMILIAR_PEERS"))
	name := os.Getenv("FAMILIAR_NAME")
	dir := os.Getenv("FAMILIAR_STATE")
	if err != nil || !backend.Addr().IsPrivate() || backend.Port() == 0 || len(peers) == 0 || name == "" || !filepath.IsAbs(dir) {
		return fmt.Errorf("invalid private configuration")
	}
	if err := os.MkdirAll(dir, 0700); err != nil {
		return err
	}
	login := filepath.Join(dir, "login.url")
	os.Remove(login)
	defer os.Remove(login)
	s := &tsnet.Server{Dir: dir, Hostname: name, UserLogf: func(string, ...any) {}}
	lc, err := s.LocalClient()
	if err != nil {
		return fmt.Errorf("cannot initialize node")
	}
	defer s.Close()
	var last string
	for {
		st, err := lc.StatusWithoutPeers(ctx)
		if err == nil {
			if st.BackendState == "Running" {
				break
			}
			if st.AuthURL != "" && st.AuthURL != last {
				if err = os.WriteFile(login+".new", []byte(st.AuthURL+"\n"), 0600); err != nil {
					return err
				}
				if err = os.Rename(login+".new", login); err != nil {
					return err
				}
				last = st.AuthURL
			}
		}
		select {
		case <-ctx.Done():
			return nil
		case <-time.After(2 * time.Second):
		}
	}
	os.Remove(login)
	listener, err := s.Listen("tcp", fmt.Sprintf(":%d", backend.Port()))
	if err != nil {
		return fmt.Errorf("cannot start listener")
	}
	defer listener.Close()
	go func() { <-ctx.Done(); listener.Close() }()
	fmt.Println("Private Familiar listener ready")
	slots := make(chan struct{}, 16)
	for {
		c, err := listener.Accept()
		if err != nil {
			if ctx.Err() != nil {
				return nil
			}
			return fmt.Errorf("listener closed")
		}
		select {
		case slots <- struct{}{}:
			go func() {
				defer func() { <-slots }()
				if !allowed(ctx, lc, c.RemoteAddr().String(), peers) {
					c.Close()
					return
				}
				forward(c, backend.String())
			}()
		default:
			c.Close()
		}
	}
}
func main() {
	log.SetOutput(io.Discard)
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
