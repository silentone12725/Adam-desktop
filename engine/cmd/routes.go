package main

import (
	"net/http"
	"sort"
	"strings"
)

// routeClass says what kind of response a route produces, so a port of the
// engine knows which routes need streaming, range or event-stream handling.
type routeClass string

const (
	routeJSON   routeClass = "json"   // buffered response (JSON, or a small plain-text body)
	routeStream routeClass = "stream" // raw byte stream: segments, images, archives, text proxied as-is
	routeRange  routeClass = "range"  // file served with byte-range support
	routeSSE    routeClass = "sse"    // text/event-stream
	routeVLC    routeClass = "vlc"    // VLC player control
	routeStatic routeClass = "static" // static files
	routeDebug  routeClass = "debug"  // only with ADAM_DEBUG=1
)

// routeRecord is one registered pattern and its class.
type routeRecord struct {
	Pattern string
	Class   routeClass
}

// routeTable is the only way routes get onto the mux: it records every
// registration so the route inventory can be generated and checked.
// TestNoRouteRegisteredOutsideTheWrapper enforces that.
type routeTable struct {
	mux     *http.ServeMux
	records []routeRecord
}

func newRouteTable(mux *http.ServeMux) *routeTable { return &routeTable{mux: mux} }

func (t *routeTable) handle(pattern string, class routeClass, h http.Handler) {
	t.records = append(t.records, routeRecord{pattern, class})
	t.mux.Handle(pattern, h)
}

func (t *routeTable) handleFunc(pattern string, class routeClass, h http.HandlerFunc) {
	t.records = append(t.records, routeRecord{pattern, class})
	t.mux.HandleFunc(pattern, h)
}

// registerRoutes registers every route in production order. A non-empty
// fontsDir adds the bundled-fonts file server. The VLC handlers read
// s.vlcPlayer per request, so they do not depend on when it is created.
func (s *APIServer) registerRoutes(t *routeTable, fontsDir string) {
	// Bundled fonts — served from fonts/ next to the engine binary so the
	// webview can load SF Pro via @font-face without depending on system fonts.
	if fontsDir != "" {
		t.handle("/fonts/", routeStatic, http.StripPrefix("/fonts/", http.FileServer(http.Dir(fontsDir))))
	}
	s.registerSystemRoutes(t)
	s.registerPlaybackRoutes(t)
	s.registerVsegRoutes(t)
	s.registerCacheRoutes(t)
	s.registerJobsRoutes(t)
	s.registerMetadataRoutes(t)
	s.registerAudioAnalysisRoutes(t)
	s.registerExportRoutes(t)
	s.registerDRMRoutes(t)
	s.registerLibraryRoutes(t)
	s.registerCatalogRoutes(t)
	s.registerRecommendationsRoutes(t)
	s.registerVLCRoutes(t)
	s.registerEQRoutes(t)
}

// routeInventoryEntry is one line of the checked-in route inventories.
type routeInventoryEntry struct {
	Method   string     `json:"method"` // "ANY" for a pattern without a method
	Path     string     `json:"path"`
	Class    routeClass `json:"class"`
	Mutating bool       `json:"mutating"`
}

func splitPattern(pattern string) (method, path string) {
	if m, p, ok := strings.Cut(pattern, " "); ok {
		return m, p
	}
	return "", pattern
}

// inventory returns the recorded routes of the wanted classes, sorted by path then method.
func (t *routeTable) inventory(want func(routeClass) bool) []routeInventoryEntry {
	out := []routeInventoryEntry{}
	for _, r := range t.records {
		if !want(r.Class) {
			continue
		}
		method, path := splitPattern(r.Pattern)
		mutating := method != "GET" && method != "HEAD"
		if method == "" {
			method = "ANY"
		}
		out = append(out, routeInventoryEntry{method, path, r.Class, mutating})
	}
	sort.Slice(out, func(i, j int) bool {
		if out[i].Path != out[j].Path {
			return out[i].Path < out[j].Path
		}
		return out[i].Method < out[j].Method
	})
	return out
}
