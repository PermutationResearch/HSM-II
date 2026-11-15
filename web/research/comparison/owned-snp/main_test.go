package main

import (
	"bytes"
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/x509"
	"crypto/x509/pkix"
	"math/big"
	"strings"
	"testing"
	"time"
)

func TestUntrustedEvidenceAndIncompletePolicyFailClosed(t *testing.T) {
	validShape := request{Attestation: []byte{0x0a, 0x00}, Nonce: strings.Repeat("ab", 32), TLSKeySHA256: strings.Repeat("cd", 32), Measurement: strings.Repeat("ef", 48), MinimumTCB: 1, MinimumLaunchTCB: 1}
	tests := []struct {
		name   string
		change func(*request)
	}{
		{"empty evidence", func(r *request) { r.Attestation = nil }},
		{"short challenge", func(r *request) { r.Nonce = "aa" }},
		{"missing key binding", func(r *request) { r.TLSKeySHA256 = "" }},
		{"missing measurement", func(r *request) { r.Measurement = "" }},
		{"missing current TCB", func(r *request) { r.MinimumTCB = 0 }},
		{"missing launch TCB", func(r *request) { r.MinimumLaunchTCB = 0 }},
		{"unsigned evidence", func(r *request) {}},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			r := validShape
			tc.change(&r)
			if err := check(context.Background(), r); err == nil {
				t.Fatal("untrusted evidence was accepted")
			}
		})
	}
}

func TestFreshCRLRejectsExpiredAndFutureLists(t *testing.T) {
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Now().UTC().Truncate(time.Second)
	issuer := &x509.Certificate{SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: "synthetic CA"}, SubjectKeyId: []byte{1}, KeyUsage: x509.KeyUsageCRLSign}
	for _, tc := range []struct {
		name     string
		from, to time.Time
		valid    bool
	}{
		{"fresh", now.Add(-time.Hour), now.Add(time.Hour), true},
		{"expired", now.Add(-2 * time.Hour), now.Add(-time.Hour), false},
		{"future", now.Add(time.Hour), now.Add(2 * time.Hour), false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			der, err := x509.CreateRevocationList(rand.Reader, &x509.RevocationList{Number: big.NewInt(1), ThisUpdate: tc.from, NextUpdate: tc.to}, issuer, key)
			if err != nil {
				t.Fatal(err)
			}
			if got := freshCRL(der, now); (got == nil) != tc.valid {
				t.Fatalf("freshness result %v, want valid=%v", got, tc.valid)
			}
		})
	}
}

func TestInvalidInputNeverProducesVerifiedOutput(t *testing.T) {
	var out bytes.Buffer
	if err := run(strings.NewReader(`{"unknown":true}`), &out); err == nil {
		t.Fatal("unknown fields must fail")
	}
	if out.Len() != 0 {
		t.Fatalf("failure emitted output: %q", out.String())
	}
}
