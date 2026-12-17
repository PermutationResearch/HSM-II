// Command quote obtains a CPU report for a locally configured TLS certificate
// and the gateway's answer-signing key.
// It must be invoked inside the measured guest by a trusted gateway.
package main

import (
	"crypto/sha256"
	"crypto/sha512"
	"crypto/x509"
	"encoding/hex"
	"encoding/json"
	"encoding/pem"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"path/filepath"

	"github.com/google/go-sev-guest/client"
	"google.golang.org/protobuf/proto"
)

type challenge struct {
	Nonce string `json:"nonce"`
}

// The answer key comes from the gateway's own command line inside the guest,
// never from the challenge, so a caller cannot have a key of theirs attested.
func reportData(nonce string, certificate []byte, answerKey string) ([64]byte, error) {
	var result [64]byte
	n, err := hex.DecodeString(nonce)
	if err != nil || len(n) != 32 {
		return result, errors.New("nonce must be 32 hexadecimal bytes")
	}
	answer, err := hex.DecodeString(answerKey)
	if err != nil || len(answer) != 32 {
		return result, errors.New("answer key must be 32 hexadecimal bytes")
	}
	block, _ := pem.Decode(certificate)
	if block == nil || block.Type != "CERTIFICATE" {
		return result, errors.New("TLS certificate is invalid")
	}
	cert, err := x509.ParseCertificate(block.Bytes)
	if err != nil {
		return result, errors.New("TLS certificate is invalid")
	}
	key := sha256.Sum256(cert.RawSubjectPublicKeyInfo)
	h := sha512.New()
	h.Write([]byte("owned-snp-tls-v2\x00"))
	h.Write(n)
	h.Write(key[:])
	h.Write(answer)
	copy(result[:], h.Sum(nil))
	return result, nil
}

func issue(input io.Reader, output io.Writer, cert []byte, answerKey string, quote func([64]byte) ([]byte, error)) error {
	var c challenge
	d := json.NewDecoder(io.LimitReader(input, 4096))
	d.DisallowUnknownFields()
	if err := d.Decode(&c); err != nil {
		return errors.New("invalid challenge")
	}
	if err := d.Decode(new(any)); err != io.EOF {
		return errors.New("expected exactly one challenge")
	}
	data, err := reportData(c.Nonce, cert, answerKey)
	if err != nil {
		return err
	}
	attestation, err := quote(data)
	if err != nil {
		return fmt.Errorf("quote unavailable: %w", err)
	}
	if len(attestation) == 0 || len(attestation) > 1024*1024 {
		return errors.New("invalid quote size")
	}
	return json.NewEncoder(output).Encode(struct {
		Attestation []byte `json:"attestation"`
	}{attestation})
}

func main() {
	certPath := flag.String("cert", "", "absolute path to the guest TLS certificate")
	answerKey := flag.String("answer-key", "", "guest Ed25519 answer-signing public key, 32 bytes of hexadecimal")
	flag.Parse()
	if !filepath.IsAbs(*certPath) || flag.NArg() != 0 {
		fmt.Fprintln(os.Stderr, "an absolute guest TLS certificate path is required")
		os.Exit(1)
	}
	cert, err := os.ReadFile(*certPath)
	if err != nil {
		fmt.Fprintln(os.Stderr, "TLS certificate unavailable")
		os.Exit(1)
	}
	err = issue(os.Stdin, os.Stdout, cert, *answerKey, func(data [64]byte) ([]byte, error) {
		provider, err := client.GetQuoteProvider()
		if err != nil {
			return nil, err
		}
		att, err := client.GetQuoteProto(provider, data)
		if err != nil {
			return nil, err
		}
		return proto.Marshal(att)
	})
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
