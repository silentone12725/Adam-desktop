package autoeq

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"
)

// Fallbacks for an output that has no preset.
const (
	FallbackOff    = "off"    // flat
	FallbackManual = "manual" // the saved manual EQ plays
)

// PresetInfo says where a device preset came from; nil means "Custom".
type PresetInfo struct {
	Model  string `json:"model"`
	Source string `json:"source,omitempty"`
	Rig    string `json:"rig,omitempty"`
	Target string `json:"target,omitempty"`
}

// Device is one output's entry. Settings nil means "no preset" (an alias-only entry).
type Device struct {
	Name     string      `json:"name"`
	Alias    string      `json:"alias,omitempty"`
	Preset   *PresetInfo `json:"preset"`
	Settings *Settings   `json:"settings"`
	Updated  time.Time   `json:"updated"`
}

// DeviceStore is eq-devices.json.
type DeviceStore struct {
	Version  int               `json:"version"`
	Enabled  bool              `json:"enabled"`
	Fallback string            `json:"fallback"`
	Devices  map[string]Device `json:"devices"`
}

// Effective is the EQ as played: with no enabled band the EQ is Off, and Off bypasses the preamp on every path.
func (s *Settings) Effective() *Settings {
	if s != nil {
		for _, b := range s.Bands {
			if b.Enabled {
				return s
			}
		}
	}
	return &Settings{Bands: []Band{}}
}

// Mode names which rule produced the active EQ.
const (
	ModeManual = "manual"
	ModeDevice = "device"
	ModeBypass = "bypass"
)

// Controller keeps the device store and the in-memory output and bypass state, and derives the active EQ.
type Controller struct {
	mu     sync.Mutex
	store  DeviceStore
	loaded bool
	key    string // current output key; "" until the main process reports one
	bypass bool
}

// Default is the process-wide controller (the FFmpeg path and the HTTP routes share it).
var Default = &Controller{}

func devicesPath() (string, error) {
	d, err := configDir()
	if err != nil {
		return "", err
	}
	return filepath.Join(d, "eq-devices.json"), nil
}

func (c *Controller) load() error {
	if c.loaded {
		return nil
	}
	c.store = DeviceStore{Version: 1, Fallback: FallbackOff, Devices: map[string]Device{}}
	p, err := devicesPath()
	if err != nil {
		return err
	}
	raw, err := os.ReadFile(p)
	if err != nil && !os.IsNotExist(err) {
		return err
	}
	if err == nil {
		if err := json.Unmarshal(raw, &c.store); err != nil {
			return fmt.Errorf("autoeq: eq-devices.json: %w", err)
		}
		if c.store.Devices == nil {
			c.store.Devices = map[string]Device{}
		}
		if c.store.Fallback != FallbackManual {
			c.store.Fallback = FallbackOff
		}
	}
	c.loaded = true
	return nil
}

func (c *Controller) save() error {
	p, err := devicesPath()
	if err != nil {
		return err
	}
	c.store.Version = 1
	raw, err := json.MarshalIndent(c.store, "", "  ")
	if err != nil {
		return err
	}
	tmp := p + ".tmp"
	if err := os.WriteFile(tmp, raw, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, p)
}

// Reset forgets the cached store and the in-memory state (tests, or after a restore).
func (c *Controller) Reset() {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.loaded, c.key, c.bypass = false, "", false
}

// Active is what plays: the settings, the mode, and the device key when the mode is "device".
func (c *Controller) Active(manual *Settings) (*Settings, string, string, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.deriveLocked(manual)
}

func (c *Controller) deriveLocked(manual *Settings) (*Settings, string, string, error) {
	if err := c.load(); err != nil {
		return manual.Effective(), ModeManual, "", err
	}
	if c.bypass {
		return &Settings{Bands: []Band{}}, ModeBypass, "", nil
	}
	if c.store.Enabled && c.key != "" {
		if d, ok := c.store.Devices[c.key]; ok && d.Settings != nil {
			return d.Settings.Effective(), ModeDevice, c.key, nil
		}
		if c.store.Fallback == FallbackOff {
			return &Settings{Bands: []Band{}}, ModeBypass, "", nil
		}
	}
	return manual.Effective(), ModeManual, "", nil
}

// ActiveNow loads the manual EQ and derives the active one; it is what the FFmpeg path reads.
func (c *Controller) ActiveNow() *Settings {
	manual, err := LoadSettings()
	if err != nil || manual == nil {
		manual = &Settings{}
	}
	s, _, _, _ := c.Active(manual)
	return s
}

// View is the store as the routes show it.
type View struct {
	Enabled  bool              `json:"enabled"`
	Fallback string            `json:"fallback"`
	Devices  map[string]Device `json:"devices"`
	Key      string            `json:"output"`
}

func (c *Controller) View() (View, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if err := c.load(); err != nil {
		return View{}, err
	}
	devs := make(map[string]Device, len(c.store.Devices))
	for k, v := range c.store.Devices {
		devs[k] = v
	}
	return View{Enabled: c.store.Enabled, Fallback: c.store.Fallback, Devices: devs, Key: c.key}, nil
}

// Device returns one entry (ok false when there is none).
func (c *Controller) Device(key string) (Device, bool, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if err := c.load(); err != nil {
		return Device{}, false, err
	}
	d, ok := c.store.Devices[key]
	return d, ok, nil
}

var ErrBadKey = errors.New("device key must be 1-200 characters")

// CheckStore validates a store a backup brings in, before anything is written: keys, label lengths, fallback.
func CheckStore(st DeviceStore) error {
	for k, d := range st.Devices {
		if err := checkKey(k); err != nil {
			return fmt.Errorf("device %q: %w", k, err)
		}
		if len(d.Alias) > 120 || len(d.Name) > 200 {
			return fmt.Errorf("device %q: alias or name is too long", k)
		}
		if d.Preset != nil && (len(d.Preset.Model) > 200 || len(d.Preset.Source) > 200 || len(d.Preset.Rig) > 200 || len(d.Preset.Target) > 200) {
			return fmt.Errorf("device %q: preset label is too long", k)
		}
	}
	return nil
}

func checkKey(key string) error {
	if key == "" || len(key) > 200 || strings.ContainsAny(key, "\x00\n\r") {
		return ErrBadKey
	}
	return nil
}

// PutPreset creates or replaces a device's preset, keeping its alias and friendly name.
func (c *Controller) PutPreset(key string, set *Settings, info *PresetInfo) error {
	if err := checkKey(key); err != nil {
		return err
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if err := c.load(); err != nil {
		return err
	}
	d := c.store.Devices[key]
	d.Settings, d.Preset, d.Updated = set, info, time.Now().UTC()
	c.store.Devices[key] = d
	return c.save()
}

// RemovePreset clears the preset and keeps the alias; an entry left with neither is deleted.
func (c *Controller) RemovePreset(key string) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	if err := c.load(); err != nil {
		return err
	}
	d, ok := c.store.Devices[key]
	if !ok {
		return nil
	}
	d.Settings, d.Preset = nil, nil
	if d.Alias == "" {
		delete(c.store.Devices, key)
	} else {
		c.store.Devices[key] = d
	}
	return c.save()
}

// SetAlias saves or clears the user's own label; an entry with neither preset nor alias is deleted.
func (c *Controller) SetAlias(key, alias string) error {
	if err := checkKey(key); err != nil {
		return err
	}
	alias = strings.TrimSpace(alias)
	if len(alias) > 120 {
		return errors.New("alias is too long")
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if err := c.load(); err != nil {
		return err
	}
	d := c.store.Devices[key]
	d.Alias, d.Updated = alias, time.Now().UTC()
	if d.Alias == "" && d.Settings == nil {
		delete(c.store.Devices, key)
	} else {
		c.store.Devices[key] = d
	}
	return c.save()
}

// SetOutputSettings changes the master switch and the fallback; nil leaves a field as it is. It clears a user bypass.
func (c *Controller) SetOutputSettings(enabled *bool, fallback *string) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	if err := c.load(); err != nil {
		return err
	}
	if fallback != nil {
		if *fallback != FallbackOff && *fallback != FallbackManual {
			return errors.New(`fallback must be "off" or "manual"`)
		}
		c.store.Fallback = *fallback
	}
	if enabled != nil {
		c.store.Enabled = *enabled
		c.bypass = false
	}
	return c.save()
}

// ReportOutput records the current output (and refreshes its friendly name). A different key clears a user bypass.
func (c *Controller) ReportOutput(key, name string) error {
	if err := checkKey(key); err != nil {
		return err
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if err := c.load(); err != nil {
		return err
	}
	if key != c.key {
		c.bypass = false
	}
	c.key = key
	if d, ok := c.store.Devices[key]; ok && name != "" && d.Name != name {
		d.Name = name
		c.store.Devices[key] = d
		return c.save()
	}
	return nil
}

// SetBypass is quick control: true = flat until the next output change, false = re-derive.
func (c *Controller) SetBypass(on bool) {
	c.mu.Lock()
	c.bypass = on
	c.mu.Unlock()
}

// Snapshot is the device store as a backup keeps it.
func (c *Controller) Snapshot() (DeviceStore, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if err := c.load(); err != nil {
		return DeviceStore{}, err
	}
	out := c.store
	out.Devices = make(map[string]Device, len(c.store.Devices))
	for k, v := range c.store.Devices {
		out.Devices[k] = v
	}
	return out, nil
}

// Restore replaces the whole store (after the caller validated every preset). The output and bypass state is kept.
func (c *Controller) Restore(st DeviceStore) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	if err := c.load(); err != nil {
		return err
	}
	if st.Devices == nil {
		st.Devices = map[string]Device{}
	}
	if st.Fallback != FallbackManual {
		st.Fallback = FallbackOff
	}
	if err := CheckStore(st); err != nil {
		return err
	}
	c.store = st
	return c.save()
}
