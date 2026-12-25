package main

import (
	"crypto/tls"
	"flag"
	"net/http"
	"os"
	"strconv"
	"strings"
	"testing"
	"time"
)

func TestLoadConfigStorefrontAndBadYAML(t *testing.T) {
	prev := Config
	defer func() { Config = prev }()
	t.Chdir(t.TempDir())
	if err := loadConfig(); err == nil {
		t.Fatal("a missing config.yaml must be reported")
	}
	for content, want := range map[string]string{"storefront: gb\n": "gb", "storefront: britain\n": "us", "{}\n": "us"} {
		Config.Storefront = ""
		os.WriteFile("config.yaml", []byte(content), 0o600)
		if err := loadConfig(); err != nil || Config.Storefront != want {
			t.Errorf("%q: storefront %q, %v", content, Config.Storefront, err)
		}
	}
	os.WriteFile("config.yaml", []byte("storefront: [\n"), 0o600)
	if err := loadConfig(); err == nil {
		t.Error("invalid YAML accepted")
	}
}

// The engine as the app runs it: serve on the given port and stop when the parent closes stdin.
func TestMainServesAndStopsWhenStdinCloses(t *testing.T) {
	prevConfig, prevArgs, prevFlags, prevStdin := Config, os.Args, flag.CommandLine, os.Stdin
	t.Cleanup(func() { Config, os.Args, flag.CommandLine, os.Stdin = prevConfig, prevArgs, prevFlags, prevStdin })
	t.Chdir(t.TempDir()) // no config.yaml, no drm directory
	certDir := t.TempDir()
	t.Setenv(loopbackCertDirEnv, certDir)
	t.Setenv("ADAM_EXIT_ON_STDIN_EOF", "1")
	t.Setenv("ADAM_AUTOEQ_WARM", "0")
	t.Setenv("ADAM_API_TOKEN", "")

	read, write, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	port := freePort(t)
	os.Stdin = read
	os.Args = []string{"engine", "--api", strconv.Itoa(port)}
	flag.CommandLine = flag.NewFlagSet("engine", flag.ContinueOnError)

	done := make(chan struct{})
	go func() { main(); close(done) }()

	// The certificate is fresh and self-signed; this request only goes to this process on loopback.
	client := &http.Client{Timeout: time.Second, Transport: &http.Transport{TLSClientConfig: &tls.Config{InsecureSkipVerify: true}}}
	url := "https://127.0.0.1:" + strconv.Itoa(port) + "/api/v1/status"
	var status int
	waitFor(t, "the API", func() bool {
		res, err := client.Get(url)
		if err != nil {
			return false
		}
		res.Body.Close()
		status = res.StatusCode
		return true
	})
	if status != http.StatusOK {
		t.Errorf("status = %d", status)
	}
	if Config.Storefront != "us" || !strings.HasPrefix(Config.Language, "en") {
		t.Errorf("defaults not applied: %q %q", Config.Storefront, Config.Language)
	}

	write.Close()
	select {
	case <-done:
	case <-time.After(10 * time.Second):
		t.Fatal("the engine did not stop when its stdin closed")
	}
	if _, err := client.Get(url); err == nil {
		t.Error("the port still answers after shutdown")
	}
}
