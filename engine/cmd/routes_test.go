package main

import (
	"bytes"
	"encoding/json"
	"go/ast"
	"go/parser"
	"go/token"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func registerForTest(t *testing.T, debug, fonts bool) *routeTable {
	t.Helper()
	if debug {
		t.Setenv("ADAM_DEBUG", "1")
	} else {
		t.Setenv("ADAM_DEBUG", "")
	}
	fontsDir := ""
	if fonts {
		fontsDir = t.TempDir()
	}
	tab := newRouteTable(http.NewServeMux())
	(&APIServer{}).registerRoutes(tab, fontsDir)
	return tab
}

func countClass(tab *routeTable, pred func(routeClass) bool) int {
	n := 0
	for _, r := range tab.records {
		if pred(r.Class) {
			n++
		}
	}
	return n
}

func isAPI(c routeClass) bool { return c != routeDebug && c != routeStatic }

// sampleRequest builds a request that must match pattern.
func sampleRequest(pattern string) *http.Request {
	method, path := splitPattern(pattern)
	if method == "" {
		method = "GET"
	}
	path = strings.NewReplacer("{id}", "abc", "{n}", "3").Replace(path)
	if path == "/fonts/" {
		path = "/fonts/x.woff2"
	}
	return httptest.NewRequest(method, path, nil)
}

func TestRouteTableRecordsEveryRoute(t *testing.T) {
	for _, debug := range []bool{false, true} {
		for _, fonts := range []bool{false, true} {
			tab := registerForTest(t, debug, fonts)
			if got := countClass(tab, isAPI); got != len(wiredRoutes) {
				t.Errorf("debug=%v fonts=%v: %d API routes recorded, want %d", debug, fonts, got, len(wiredRoutes))
			}
			wantDebug, wantStatic := 0, 0
			if debug {
				wantDebug = 5
			}
			if fonts {
				wantStatic = 1
			}
			if got := countClass(tab, func(c routeClass) bool { return c == routeDebug }); got != wantDebug {
				t.Errorf("debug=%v: %d debug routes, want %d", debug, got, wantDebug)
			}
			if got := countClass(tab, func(c routeClass) bool { return c == routeStatic }); got != wantStatic {
				t.Errorf("fonts=%v: %d static routes, want %d", fonts, got, wantStatic)
			}
			for _, r := range tab.records {
				if _, pat := tab.mux.Handler(sampleRequest(r.Pattern)); pat != r.Pattern {
					t.Errorf("sample request for %q routed to %q", r.Pattern, pat)
				}
			}
		}
	}
}

func TestWiredRoutesAreTheRecordedAPIRoutes(t *testing.T) {
	tab := registerForTest(t, false, false)
	recorded := map[string]bool{}
	for _, r := range tab.records {
		recorded[r.Pattern] = true
	}
	for _, rt := range wiredRoutes {
		if !recorded[rt.pattern] {
			t.Errorf("wiredRoutes has %q, which is not registered", rt.pattern)
		}
		delete(recorded, rt.pattern)
	}
	for p := range recorded {
		t.Errorf("route %q is registered but missing from wiredRoutes", p)
	}
}

// TestNoRouteRegisteredOutsideTheWrapper parses every non-test source file and
// fails on any Handle/HandleFunc call that is not inside a routeTable method.
func TestNoRouteRegisteredOutsideTheWrapper(t *testing.T) {
	files, err := filepath.Glob("*.go")
	if err != nil {
		t.Fatal(err)
	}
	fset := token.NewFileSet()
	for _, name := range files {
		if strings.HasSuffix(name, "_test.go") {
			continue
		}
		f, err := parser.ParseFile(fset, name, nil, 0)
		if err != nil {
			t.Fatal(err)
		}
		for _, decl := range f.Decls {
			inWrapper := false
			if fd, ok := decl.(*ast.FuncDecl); ok && name == "routes.go" && fd.Recv != nil && len(fd.Recv.List) == 1 {
				if star, ok := fd.Recv.List[0].Type.(*ast.StarExpr); ok {
					if id, ok := star.X.(*ast.Ident); ok && id.Name == "routeTable" {
						inWrapper = true
					}
				}
			}
			ast.Inspect(decl, func(n ast.Node) bool {
				call, ok := n.(*ast.CallExpr)
				if !ok {
					return true
				}
				if sel, ok := call.Fun.(*ast.SelectorExpr); ok && (sel.Sel.Name == "Handle" || sel.Sel.Name == "HandleFunc") && !inWrapper {
					t.Errorf("%s: %s registers a route outside the routeTable wrapper", fset.Position(call.Pos()), sel.Sel.Name)
				}
				return true
			})
		}
	}
}

func checkInventory(t *testing.T, name string, entries []routeInventoryEntry) {
	t.Helper()
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetIndent("", "  ")
	if err := enc.Encode(entries); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join("..", "..", "verification", "routes", name)
	if os.Getenv("ADAM_UPDATE_ROUTES") == "1" {
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, buf.Bytes(), 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	have, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("%s: %v (run with ADAM_UPDATE_ROUTES=1 to generate)", path, err)
	}
	if !bytes.Equal(have, buf.Bytes()) {
		t.Errorf("%s is stale; run ADAM_UPDATE_ROUTES=1 go test -run TestRouteInventoryIsCurrent ./cmd/", path)
	}
}

func TestRouteInventoryIsCurrent(t *testing.T) {
	tab := registerForTest(t, true, true)
	checkInventory(t, "routes.json", tab.inventory(isAPI))
	checkInventory(t, "static-routes.json", tab.inventory(func(c routeClass) bool { return c == routeStatic }))
	checkInventory(t, "debug-routes.json", tab.inventory(func(c routeClass) bool { return c == routeDebug }))
}
