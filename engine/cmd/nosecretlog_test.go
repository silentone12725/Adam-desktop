package main

import (
	"go/ast"
	"go/parser"
	"go/token"
	"io/fs"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

var secretName = regexp.MustCompile(`(?i)token|password|passwd|cookie|authorization|secret|apikey|api_key|bearer|credential`)

// isLogCall reports whether call writes a log line: log.Print*, vlog.Print*, or fmt.Fprint* to os.Stderr.
func isLogCall(call *ast.CallExpr) bool {
	sel, ok := call.Fun.(*ast.SelectorExpr)
	if !ok {
		return false
	}
	pkg, ok := sel.X.(*ast.Ident)
	if !ok {
		return false
	}
	switch {
	case (pkg.Name == "log" || pkg.Name == "vlog") && strings.HasPrefix(sel.Sel.Name, "Print"):
		return true
	case pkg.Name == "fmt" && strings.HasPrefix(sel.Sel.Name, "Fprint") && len(call.Args) > 0:
		w, ok := call.Args[0].(*ast.SelectorExpr)
		if !ok {
			return false
		}
		p, ok := w.X.(*ast.Ident)
		return ok && p.Name == "os" && w.Sel.Name == "Stderr"
	}
	return false
}

// secretArgs returns the secret-named values a log call interpolates. len(x) and cap(x) are fine: the existing
// statements print only lengths, and that is the rule.
func secretArgs(call *ast.CallExpr) []string {
	var found []string
	for _, arg := range call.Args {
		ast.Inspect(arg, func(n ast.Node) bool {
			switch v := n.(type) {
			case *ast.CallExpr:
				if id, ok := v.Fun.(*ast.Ident); ok && (id.Name == "len" || id.Name == "cap") {
					return false
				}
			case *ast.Ident:
				if secretName.MatchString(v.Name) {
					found = append(found, v.Name)
				}
			case *ast.BasicLit:
				// Format strings and messages may mention the word ("token len=%d").
			}
			return true
		})
	}
	return found
}

func scanForSecretLogs(t *testing.T, src string) []string {
	t.Helper()
	f, err := parser.ParseFile(token.NewFileSet(), "x.go", src, 0)
	if err != nil {
		t.Fatal(err)
	}
	var found []string
	ast.Inspect(f, func(n ast.Node) bool {
		if call, ok := n.(*ast.CallExpr); ok && isLogCall(call) {
			found = append(found, secretArgs(call)...)
		}
		return true
	})
	return found
}

func TestScannerFlagsSecretInterpolation(t *testing.T) {
	bad := `package p
import ("log";"fmt";"os")
func f(token string, s struct{ Cookie string }) {
	log.Printf("t=%s", token)
	vlog.Printf("c=%s", s.Cookie)
	fmt.Fprintf(os.Stderr, "x %v", mkMusicToken)
}`
	if got := scanForSecretLogs(t, bad); len(got) != 3 {
		t.Fatalf("flagged %v, want 3", got)
	}
	good := `package p
import "log"
func f(token string) { log.Printf("token len=%d", len(token)) }`
	if got := scanForSecretLogs(t, good); len(got) != 0 {
		t.Fatalf("flagged %v", got)
	}
}

func TestNoSecretInterpolatedIntoLogs(t *testing.T) {
	root := ".."
	fset := token.NewFileSet()
	err := filepath.WalkDir(root, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.IsDir() || !strings.HasSuffix(path, ".go") || strings.HasSuffix(path, "_test.go") {
			return nil
		}
		f, perr := parser.ParseFile(fset, path, nil, 0)
		if perr != nil {
			t.Errorf("%s: %v", path, perr)
			return nil
		}
		ast.Inspect(f, func(n ast.Node) bool {
			if call, ok := n.(*ast.CallExpr); ok && isLogCall(call) {
				for _, name := range secretArgs(call) {
					t.Errorf("%s: log call interpolates %q; log its length instead", fset.Position(call.Pos()), name)
				}
			}
			return true
		})
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
}
