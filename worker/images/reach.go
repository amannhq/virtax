package main

import (
	"context"
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"net/netip"
	"strings"
	"syscall"
	"time"
)

// reachJSON is what the caller says a fetch may reach: anywhere (the
// operator's own images), or public addresses and the registries the cluster
// keeps a credential for, never the cluster's own addresses. Public names
// addresses a test treats as public; nothing else gives it.
type reachJSON struct {
	Anywhere   bool     `json:"anywhere"`
	Registries []string `json:"registries"`
	Denied     []string `json:"denied"`
	Public     []string `json:"public"`
}

type reach struct {
	anywhere bool
	known    map[string]bool
	denied   []netip.Prefix
	own      []netip.Prefix
	public   map[netip.Addr]bool
}

// notPublic says why an address was never asked.
type notPublic struct {
	addr netip.Addr
}

func (e *notPublic) Error() string {
	return fmt.Sprintf("%s is not a public address, and a disk is fetched only from a public address or from a registry the cluster keeps a credential for", e.addr)
}

var neverPublic = func() []netip.Prefix {
	var prefixes []netip.Prefix
	for _, text := range []string{
		"0.0.0.0/8", "100.64.0.0/10", "192.0.0.0/24", "192.0.2.0/24", "198.18.0.0/15",
		"198.51.100.0/24", "203.0.113.0/24", "240.0.0.0/4",
		"::/96", "64:ff9b::/96", "64:ff9b:1::/48", "100::/64", "2001:db8::/32", "2002::/16",
	} {
		prefixes = append(prefixes, netip.MustParsePrefix(text))
	}
	return prefixes
}()

// public is whether `addr` is an address of the internet at large: not the
// host's own, not loopback, link-local, private, shared (100.64/10),
// multicast, unspecified or reserved, nor such an address in an IPv6 form.
func public(addr netip.Addr) bool {
	addr = addr.Unmap()
	if !addr.IsValid() || addr.IsUnspecified() || addr.IsLoopback() || addr.IsPrivate() ||
		addr.IsLinkLocalUnicast() || addr.IsLinkLocalMulticast() ||
		addr.IsInterfaceLocalMulticast() || addr.IsMulticast() {
		return false
	}
	for _, prefix := range neverPublic {
		if prefix.Contains(addr) {
			return false
		}
	}
	return true
}

// registryKeys is the host:port pairs a registry named `name` is dialed at.
func registryKeys(name string) []string {
	name = strings.ToLower(strings.TrimSuffix(strings.TrimSpace(name), "/"))
	if name == "" {
		return nil
	}
	if host, port, err := net.SplitHostPort(name); err == nil {
		return []string{net.JoinHostPort(host, port)}
	}
	host := strings.TrimSuffix(strings.TrimPrefix(name, "["), "]")
	return []string{net.JoinHostPort(host, "443"), net.JoinHostPort(host, "80")}
}

// deniedPrefixes reads each of `named` as an address, a block or a
// host[:port], a name resolved to every address it has.
func deniedPrefixes(named []string) []netip.Prefix {
	var prefixes []netip.Prefix
	add := func(addr netip.Addr) {
		addr = addr.Unmap()
		prefixes = append(prefixes, netip.PrefixFrom(addr, addr.BitLen()))
	}
	for _, text := range named {
		text = strings.TrimSpace(text)
		if prefix, err := netip.ParsePrefix(text); err == nil {
			prefixes = append(prefixes, prefix.Masked())
			continue
		}
		host := text
		if h, _, err := net.SplitHostPort(text); err == nil {
			host = h
		}
		host = strings.TrimSuffix(strings.TrimPrefix(host, "["), "]")
		if addr, err := netip.ParseAddr(host); err == nil {
			add(addr)
			continue
		}
		if host == "" {
			continue
		}
		addrs, _ := net.DefaultResolver.LookupNetIP(context.Background(), "ip", host)
		for _, addr := range addrs {
			add(addr)
		}
	}
	return prefixes
}

// ownPrefixes is the host's own addresses, every interface's.
func ownPrefixes() []netip.Prefix {
	var prefixes []netip.Prefix
	interfaces, err := net.InterfaceAddrs()
	if err != nil {
		return prefixes
	}
	for _, own := range interfaces {
		if prefix, err := netip.ParsePrefix(own.String()); err == nil {
			addr := prefix.Addr().Unmap()
			prefixes = append(prefixes, netip.PrefixFrom(addr, addr.BitLen()))
		}
	}
	return prefixes
}

func reachOf(text string) (*reach, error) {
	var said reachJSON
	if err := json.Unmarshal([]byte(text), &said); err != nil {
		return nil, fmt.Errorf("what the fetch may reach does not read: %w", err)
	}
	if said.Anywhere {
		return &reach{anywhere: true}, nil
	}
	r := &reach{known: map[string]bool{}, public: map[netip.Addr]bool{}}
	for _, registry := range said.Registries {
		for _, key := range registryKeys(registry) {
			r.known[key] = true
		}
	}
	r.denied = deniedPrefixes(said.Denied)
	r.own = ownPrefixes()
	for _, text := range said.Public {
		if addr, err := netip.ParseAddr(text); err == nil {
			r.public[addr.Unmap()] = true
		}
	}
	return r, nil
}

// allowed is whether `addr`, the address about to be dialed, may be asked.
func (r *reach) allowed(addr netip.Addr) error {
	addr = addr.Unmap()
	for _, prefix := range r.denied {
		if prefix.Contains(addr) {
			return &notPublic{addr: addr}
		}
	}
	if r.public[addr] {
		return nil
	}
	for _, prefix := range r.own {
		if prefix.Contains(addr) {
			return &notPublic{addr: addr}
		}
	}
	if public(addr) {
		return nil
	}
	return &notPublic{addr: addr}
}

// control judges each connection on the address it dials, after the name
// was resolved: every redirect, blob and token endpoint is dialed through it.
func (r *reach) control(network, address string, _ syscall.RawConn) error {
	dialed, err := netip.ParseAddrPort(address)
	if err != nil {
		return fmt.Errorf("the address %s does not read: %w", address, err)
	}
	return r.allowed(dialed.Addr())
}

// transport is the HTTP transport a fetch dials through: as Go's own when it
// may reach anywhere; otherwise without a proxy, each connection judged on
// its address, but a registry the cluster keeps a credential for, which is
// dialed wherever it is.
func (r *reach) transport() http.RoundTripper {
	base := http.DefaultTransport.(*http.Transport).Clone()
	if r.anywhere {
		return base
	}
	base.Proxy = nil
	guarded := &net.Dialer{Timeout: 30 * time.Second, KeepAlive: 30 * time.Second, Control: r.control}
	plain := &net.Dialer{Timeout: 30 * time.Second, KeepAlive: 30 * time.Second}
	base.DialContext = func(ctx context.Context, network, address string) (net.Conn, error) {
		if r.known[strings.ToLower(address)] {
			return plain.DialContext(ctx, network, address)
		}
		return guarded.DialContext(ctx, network, address)
	}
	return base
}
