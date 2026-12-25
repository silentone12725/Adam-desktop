package wv

import (
	"crypto/rsa"
	"crypto/x509"
	"math/big"
	"reflect"
	"testing"

	"google.golang.org/protobuf/reflect/protoreflect"
)

// Keys that cannot do their job are errors, not unsigned or unencrypted requests.
func TestUnusableKeysFailTheRequest(t *testing.T) {
	c, _ := newTestCDM(t)
	if _, err := c.GetLicenseKeys([]byte{0xff, 0xff}, nil); err == nil {
		t.Error("a garbage licence request was accepted")
	}

	short := &rsa.PublicKey{N: new(big.Int).Sub(new(big.Int).Lsh(big.NewInt(1), 256), big.NewInt(189)), E: 65537}
	c.privacyMode = true
	c.signedDeviceCertificate = &SignedDeviceCertificate{XDeviceCertificate: &DeviceCertificate{PublicKey: x509.MarshalPKCS1PublicKey(short), ServiceId: []byte("s")}}
	if _, err := c.GetLicenseRequest(); err == nil {
		t.Error("the client ID was wrapped with a 256 bit service key")
	}
	c.signedDeviceCertificate.XDeviceCertificate.PublicKey = []byte("not a key")
	if _, err := c.GetLicenseRequest(); err == nil {
		t.Error("an unparsable service key was accepted")
	}

	c.privacyMode = false
	c.privateKey = &rsa.PrivateKey{PublicKey: *short, D: big.NewInt(3), Primes: []*big.Int{big.NewInt(3), big.NewInt(5)}}
	if _, err := c.GetLicenseRequest(); err == nil {
		t.Error("signed with an invalid private key")
	}
}

// A message built as a plain struct reports its own descriptor too.
func TestProtoReflectOnZeroStructs(t *testing.T) {
	for _, d := range protoMessages(t) {
		zero := reflect.New(reflect.TypeOf(newGoMessage(t, d)).Elem()).Interface().(protoreflect.ProtoMessage)
		if got := zero.ProtoReflect().Descriptor().FullName(); got != d.FullName() {
			t.Errorf("%s: descriptor %s", d.FullName(), got)
		}
		nilMsg := reflect.Zero(reflect.TypeOf(zero)).Interface().(protoreflect.ProtoMessage)
		if got := nilMsg.ProtoReflect(); got.IsValid() || got.Descriptor().FullName() != d.FullName() {
			t.Errorf("%s: a nil message must be an invalid, typed view", d.FullName())
		}
	}
}
