package main

import (
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"crypto/sha512"
	"crypto/x509"
	"encoding/json"
	"encoding/pem"
	"math/big"
	"strings"
	"testing"
)

func TestQuoteBindsTheLocallyConfiguredCertificate(t *testing.T) {
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	template := &x509.Certificate{SerialNumber: big.NewInt(1)}
	der, err := x509.CreateCertificate(rand.Reader, template, template, &key.PublicKey, key)
	if err != nil {
		t.Fatal(err)
	}
	cert, err := x509.ParseCertificate(der)
	if err != nil {
		t.Fatal(err)
	}
	pemCert := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der})
	nonce := strings.Repeat("ab", 32)
	var out bytes.Buffer
	called := false
	err = issue(strings.NewReader(`{"nonce":"`+nonce+`"}`), &out, pemCert, func(data [64]byte) ([]byte, error) {
		called = true
		keyHash := sha256.Sum256(cert.RawSubjectPublicKeyInfo)
		h := sha512.New()
		h.Write([]byte("owned-snp-tls-v1\x00"))
		h.Write(bytes.Repeat([]byte{0xab}, 32))
		h.Write(keyHash[:])
		if !bytes.Equal(data[:], h.Sum(nil)) {
			t.Error("report data does not bind the configured certificate and challenge")
		}
		return []byte("synthetic quote"), nil
	})
	if err != nil {
		t.Fatal(err)
	}
	if !called {
		t.Fatal("quote provider was not called")
	}
	var reply struct {
		Attestation []byte `json:"attestation"`
	}
	if err = json.Unmarshal(out.Bytes(), &reply); err != nil || string(reply.Attestation) != "synthetic quote" {
		t.Fatalf("unexpected reply: %v", err)
	}
}

func TestQuoteRejectsBadInputBeforeCallingProvider(t *testing.T) {
	called := false
	var out bytes.Buffer
	err := issue(strings.NewReader(`{"nonce":"short","tls_key_sha256":"attacker"}`), &out, nil, func([64]byte) ([]byte, error) { called = true; return nil, nil })
	if err == nil || called || out.Len() != 0 {
		t.Fatal("invalid challenge reached the quote provider")
	}
}
