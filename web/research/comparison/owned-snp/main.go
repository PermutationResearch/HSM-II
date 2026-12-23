// Command owned-snp verifies one AMD SEV-SNP CPU attestation. It does not
// establish GPU confidentiality or establish that a model is in the guest.
package main

import (
	"context"
	"crypto/sha512"
	"crypto/x509"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"time"

	"github.com/google/go-sev-guest/abi"
	"github.com/google/go-sev-guest/kds"
	spb "github.com/google/go-sev-guest/proto/sevsnp"
	"github.com/google/go-sev-guest/validate"
	"github.com/google/go-sev-guest/verify"
	"google.golang.org/protobuf/proto"
)

// The caller must independently supply the challenge, TLS key hash and policy;
// none may come from the untrusted server's response. The answer key is the
// server's claim: it is accepted only because the signed report data binds it.
type request struct {
	Attestation      []byte `json:"attestation"`    // base64-encoded protobuf
	Nonce            string `json:"nonce"`          // 32 random bytes, hex
	TLSKeySHA256     string `json:"tls_key_sha256"` // SHA-256 of TLS SPKI, hex
	AnswerKey        string `json:"answer_key"`     // guest Ed25519 answer-signing public key, hex
	Measurement      string `json:"measurement"`    // owner-approved 48-byte launch measurement, hex
	MinimumTCB       uint64 `json:"minimum_tcb,string"`
	MinimumLaunchTCB uint64 `json:"minimum_launch_tcb,string"`
}

// The upstream library validates the CRL signature and ASK revocation, but
// does not reject an expired freshly fetched CRL. Check freshness before use.
type crlGetter struct{}

func (crlGetter) Get(address string) ([]byte, error) {
	return crlGetter{}.GetContext(context.Background(), address)
}

func (crlGetter) GetContext(ctx context.Context, address string) ([]byte, error) {
	u, err := url.Parse(address)
	if err != nil || u.Scheme != "https" || u.Host != "kdsintf.amd.com" || u.User != nil {
		return nil, errors.New("untrusted AMD CRL URL")
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, address, nil)
	if err != nil {
		return nil, err
	}
	client := &http.Client{Timeout: 20 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return errors.New("CRL redirects are not allowed") }}
	resp, err := client.Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return nil, errors.New("AMD CRL unavailable")
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, 4*1024*1024+1))
	if err != nil {
		return nil, err
	}
	if len(body) > 4*1024*1024 {
		return nil, errors.New("AMD CRL too large")
	}
	if err := freshCRL(body, time.Now()); err != nil {
		return nil, err
	}
	return body, nil
}

func freshCRL(body []byte, now time.Time) error {
	crl, err := x509.ParseRevocationList(body)
	if err != nil || crl.ThisUpdate.After(now) || crl.NextUpdate.IsZero() || !crl.NextUpdate.After(now) {
		return errors.New("AMD CRL is invalid or stale")
	}
	return nil
}

func exactHex(s string, n int) ([]byte, error) {
	b, err := hex.DecodeString(s)
	if err != nil || len(b) != n {
		return nil, fmt.Errorf("expected %d bytes of hexadecimal", n)
	}
	return b, nil
}

func check(ctx context.Context, r request) error {
	opts := verify.DefaultOptions()
	opts.CheckRevocations = true
	opts.DisableCertFetching = true // the quote must include its certificate chain
	opts.Getter = crlGetter{}
	return checkWithOptions(ctx, r, opts)
}

// Options are injectable only inside this package so tests can use synthetic
// AMD roots. The command always uses the fixed production options above.
func checkWithOptions(ctx context.Context, r request, opts *verify.Options) error {
	if len(r.Attestation) == 0 || len(r.Attestation) > 1024*1024 {
		return errors.New("invalid attestation size")
	}
	nonce, err := exactHex(r.Nonce, 32)
	if err != nil {
		return fmt.Errorf("nonce: %w", err)
	}
	key, err := exactHex(r.TLSKeySHA256, 32)
	if err != nil {
		return fmt.Errorf("TLS key hash: %w", err)
	}
	answerKey, err := exactHex(r.AnswerKey, 32)
	if err != nil {
		return fmt.Errorf("answer key: %w", err)
	}
	measurement, err := exactHex(r.Measurement, 48)
	if err != nil {
		return fmt.Errorf("measurement: %w", err)
	}
	if r.MinimumTCB == 0 || r.MinimumLaunchTCB == 0 {
		return errors.New("explicit current and launch TCB minimums are required")
	}
	h := sha512.New()
	h.Write([]byte("owned-snp-tls-v2\x00"))
	h.Write(nonce)
	h.Write(key)
	h.Write(answerKey)
	var att spb.Attestation
	if err := proto.Unmarshal(r.Attestation, &att); err != nil {
		return fmt.Errorf("invalid attestation: %w", err)
	}
	if err := verify.SnpAttestationContext(ctx, &att, opts); err != nil {
		return fmt.Errorf("signature, chain or revocation: %w", err)
	}
	vmpl := 0
	policy := &validate.Options{GuestPolicy: abi.SnpPolicy{}, ReportData: h.Sum(nil), Measurement: measurement,
		MinimumTCB: kds.DecomposeTCBVersion(kds.TCBVersion(r.MinimumTCB)), MinimumLaunchTCB: kds.DecomposeTCBVersion(kds.TCBVersion(r.MinimumLaunchTCB)), VMPL: &vmpl}
	if err := validate.SnpAttestation(&att, policy); err != nil {
		return fmt.Errorf("attestation policy: %w", err)
	}
	return nil
}

func run(input io.Reader, output io.Writer) error {
	var req request
	d := json.NewDecoder(io.LimitReader(input, 2*1024*1024))
	d.DisallowUnknownFields()
	if err := d.Decode(&req); err != nil {
		return fmt.Errorf("invalid request: %w", err)
	}
	if err := d.Decode(new(any)); err != io.EOF {
		return errors.New("expected exactly one JSON request")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	if err := check(ctx, req); err != nil {
		return err
	}
	return json.NewEncoder(output).Encode(map[string]string{"status": "verified", "scope": "amd-sev-snp-cpu", "measurement": req.Measurement})
}

func main() {
	if err := run(os.Stdin, os.Stdout); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
