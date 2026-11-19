package main

import (
	"bytes"
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha512"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/binary"
	"encoding/hex"
	"math/big"
	"strings"
	"testing"
	"time"

	"github.com/google/go-sev-guest/abi"
	"github.com/google/go-sev-guest/client"
	"github.com/google/go-sev-guest/kds"
	fake "github.com/google/go-sev-guest/testing"
	"github.com/google/go-sev-guest/verify"
	"github.com/google/go-sev-guest/verify/trust"
	"google.golang.org/protobuf/proto"
)

type fixedCRL []byte

func (f fixedCRL) Get(string) ([]byte, error) { return f, nil }

func TestSignedSyntheticReportBindsChallengeKeyAndMeasurement(t *testing.T) {
	now := time.Now().UTC().Truncate(time.Second)
	r := request{Nonce: strings.Repeat("ab", 32), TLSKeySHA256: strings.Repeat("cd", 32), AnswerKey: strings.Repeat("9c", 32), Measurement: strings.Repeat("ef", 48), MinimumTCB: 1, MinimumLaunchTCB: 1}
	nonce, _ := hex.DecodeString(r.Nonce)
	key, _ := hex.DecodeString(r.TLSKeySHA256)
	answerKey, _ := hex.DecodeString(r.AnswerKey)
	measurement, _ := hex.DecodeString(r.Measurement)
	h := sha512.New()
	h.Write([]byte("owned-snp-tls-v2\x00"))
	h.Write(nonce)
	h.Write(key)
	h.Write(answerKey)
	var reportData [64]byte
	copy(reportData[:], h.Sum(nil))
	raw := fake.TestRawReport(reportData)
	binary.LittleEndian.PutUint64(raw[0x08:0x10], abi.SnpPolicyToBytes(abi.SnpPolicy{}))
	copy(raw[0x90:0xc0], measurement)
	for _, offset := range []int{0x38, 0x180, 0x1e0, 0x1f0} {
		binary.LittleEndian.PutUint64(raw[offset:offset+8], 1)
	}
	builder := &fake.AmdSignerBuilder{Keys: fake.DefaultAmdKeys(), ProductName: "Milan-B1", CSPID: "synthetic", ArkCreationTime: now, AskCreationTime: now, AsvkCreationTime: now, VcekCreationTime: now, VlekCreationTime: now, TCB: 1,
		VcekCustom: fake.CertOverride{Extensions: fake.CustomExtensions(kds.DecomposeTCBVersion(1), make([]byte, 64), "synthetic", "Milan-B1")}}
	signer, err := builder.TestOnlyCertChain()
	if err != nil {
		t.Fatal(err)
	}
	qp, err := fake.TcQuoteProvider([]fake.TestCase{{Input: reportData, Output: raw}}, &fake.DeviceOptions{Now: now, Signer: signer, Product: abi.DefaultSevProduct()})
	if err != nil {
		t.Fatal(err)
	}
	att, err := client.GetQuoteProto(qp, reportData)
	if err != nil {
		t.Fatal(err)
	}
	r.Attestation, err = proto.Marshal(att)
	if err != nil {
		t.Fatal(err)
	}
	crl, err := x509.CreateRevocationList(rand.Reader, &x509.RevocationList{Number: big.NewInt(1), ThisUpdate: now.Add(-time.Minute), NextUpdate: now.Add(time.Hour)}, signer.Ark, signer.Keys.Ark)
	if err != nil {
		t.Fatal(err)
	}
	opts := &verify.Options{CheckRevocations: true, DisableCertFetching: true, Getter: fixedCRL(crl), Now: now, Product: abi.DefaultSevProduct(), TrustedRoots: map[string][]*trust.AMDRootCerts{"Milan": {{ProductLine: "Milan", ProductCerts: &trust.ProductCerts{Ark: signer.Ark, Ask: signer.Ask}}}}}
	if err := checkWithOptions(context.Background(), r, opts); err != nil {
		t.Fatalf("valid synthetic report rejected: %v", err)
	}
	for _, tc := range []struct {
		name   string
		change func(*request)
	}{
		{"challenge", func(v *request) { v.Nonce = strings.Repeat("aa", 32) }},
		{"TLS key", func(v *request) { v.TLSKeySHA256 = strings.Repeat("cc", 32) }},
		{"answer key", func(v *request) { v.AnswerKey = strings.Repeat("9d", 32) }},
		{"measurement", func(v *request) { v.Measurement = strings.Repeat("ee", 48) }},
		{"TCB", func(v *request) { v.MinimumTCB = 2 }},
	} {
		t.Run(tc.name, func(t *testing.T) {
			changed := r
			tc.change(&changed)
			if err := checkWithOptions(context.Background(), changed, opts); err == nil {
				t.Fatal("mismatched synthetic report accepted")
			}
		})
	}
}

func TestUntrustedEvidenceAndIncompletePolicyFailClosed(t *testing.T) {
	validShape := request{Attestation: []byte{0x0a, 0x00}, Nonce: strings.Repeat("ab", 32), TLSKeySHA256: strings.Repeat("cd", 32), AnswerKey: strings.Repeat("9c", 32), Measurement: strings.Repeat("ef", 48), MinimumTCB: 1, MinimumLaunchTCB: 1}
	tests := []struct {
		name   string
		change func(*request)
	}{
		{"empty evidence", func(r *request) { r.Attestation = nil }},
		{"short challenge", func(r *request) { r.Nonce = "aa" }},
		{"missing key binding", func(r *request) { r.TLSKeySHA256 = "" }},
		{"missing answer key", func(r *request) { r.AnswerKey = "" }},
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
