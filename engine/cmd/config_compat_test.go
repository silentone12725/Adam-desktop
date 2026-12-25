package main

// Cross-engine fixture for config.yaml parsing: ADAM_COMPAT_WRITE=<dir> go test ./cmd -run TestConfigCompatWrite
// records what yaml.v2 makes of each input; the Rust port must agree (engine-rs/crates/core, config tests).

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"engine/utils/config"

	"gopkg.in/yaml.v2"
)

type configCase struct {
	Name       string `json:"name"`
	Input      string `json:"input"`
	Error      bool   `json:"error"`
	Storefront string `json:"storefront"`
	AlacMax    int    `json:"alac_max"`
	Token      string `json:"media_user_token"`
	SaveLrc    bool   `json:"save_lrc_file"`
	DRMBaseDir string `json:"drm_base_dir"`
	FloorKbps  int    `json:"export_throttle_floor_kbps"`
}

var configCompatInputs = []struct{ name, in string }{
	{"plain", "storefront: de\nalac-max: 96000\nmedia-user-token: abc\n"},
	{"empty", ""},
	{"comment only", "# nothing here\n"},
	{"unknown key", "storefront: gb\nnot-a-key: 1\n"},
	{"short storefront", "storefront: u\n"},
	{"long storefront", "storefront: usa\n"},
	{"quoted number storefront", "storefront: \"12\"\n"},
	{"yes is a bool", "save-lrc-file: yes\n"},
	{"on is a bool", "save-lrc-file: on\n"},
	{"true", "save-lrc-file: true\n"},
	{"True", "save-lrc-file: True\n"},
	{"bool as int", "save-lrc-file: 1\n"},
	{"string for int", "alac-max: loud\n"},
	{"float for int", "alac-max: 1.5\n"},
	{"hex int", "alac-max: 0x10\n"},
	{"octal-looking int", "alac-max: 010\n"},
	{"negative int", "alac-max: -5\n"},
	{"int for string", "media-user-token: 12345\n"},
	{"bool for string", "media-user-token: true\n"},
	{"null string", "media-user-token: ~\nstorefront: fr\n"},
	{"duplicate key", "storefront: de\nstorefront: fr\n"},
	{"bad yaml", "storefront: [a, b\n"},
	{"tab indent", "storefront:\tde\n"},
	{"document marker", "---\nstorefront: jp\n"},
	{"flow mapping", "{storefront: it, alac-max: 5}\n"},
	{"list at top", "- a\n- b\n"},
	{"drm keys", "drm-base-dir: /x/drm\nexport-throttle-floor-kbps: 64\n"},
	{"crlf", "storefront: es\r\nalac-max: 7\r\n"},
	{"tab: several tabs", "storefront:\t\t\tde\nalac-max:\t3\n"},
	{"tab: inside double quotes", "media-user-token: \"a:\tb\"\n"},
	{"tab: inside single quotes", "media-user-token: 'a:\tb'\n"},
	{"tab: inside a comment", "storefront: de # note:\tx\n"},
	{"tab: block scalar keeps its text", "media-user-token: |\n  a:\tb\n  c:\td\nstorefront: fr\n"},
	{"tab: folded scalar keeps its text", "media-user-token: >\n  a:\tb\nstorefront: it\n"},
	{"tab: block scalar then a key with a tab", "media-user-token: |-\n  x:\ty\nalac-max:\t9\n"},
	{"tab: flow mapping", "{storefront:\tde, alac-max:\t4}\n"},
	{"tab: in a plain value", "media-user-token: a:\tb\n"},
	{"tab: key with colon inside quotes", "\"storefront\":\tgb\n"},
	{"tab: after a quoted colon then a real separator", "media-user-token: \"x:\"\tz\n"},
	{"tab: before the value only", "storefront: \tde\n"},
	{"tab: nested then top level", "not-a-key:\n  inner:\t1\nstorefront:\tjp\n"},
}

func TestConfigCompatWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("ADAM_COMPAT_WRITE not set")
	}
	var out []configCase
	for _, c := range configCompatInputs {
		var cfg config.ConfigSet
		err := yaml.Unmarshal([]byte(c.in), &cfg)
		cc := configCase{Name: c.name, Input: c.in, Error: err != nil}
		if err == nil {
			if len(cfg.Storefront) != 2 {
				cfg.Storefront = "us"
			}
			cc.Storefront, cc.AlacMax, cc.Token = cfg.Storefront, cfg.AlacMax, cfg.MediaUserToken
			cc.SaveLrc, cc.DRMBaseDir, cc.FloorKbps = cfg.SaveLrcFile, cfg.DRMBaseDir, cfg.ExportThrottleFloorKbps
		}
		out = append(out, cc)
	}
	b, _ := json.MarshalIndent(out, "", "  ")
	if err := os.WriteFile(filepath.Join(dir, "cases.json"), append(b, '\n'), 0o644); err != nil {
		t.Fatal(err)
	}
}
