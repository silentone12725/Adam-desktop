// Package safehttp holds the two small HTTP policies every outbound client here needs: do not carry user
// tokens across a redirect to another host, and never put a signed URL's query string into a log line or error.
package safehttp

import (
	"errors"
	"net/http"
	"net/url"
)

const maxRedirects = 10

// sensitiveHeaders are stripped when a redirect leaves the original host. net/http already drops
// Authorization and Cookie there; the Apple user token travels in its own header and would otherwise follow.
var sensitiveHeaders = []string{"Media-User-Token", "X-Apple-Music-User-Token", "Authorization", "Cookie"}

// CheckRedirect is an http.Client.CheckRedirect: at most ten hops, no https to http downgrade, and the user's
// tokens stay with the host they were meant for.
func CheckRedirect(req *http.Request, via []*http.Request) error {
	if len(via) >= maxRedirects {
		return errors.New("stopped after 10 redirects")
	}
	first := via[0]
	if first.URL.Scheme == "https" && req.URL.Scheme != "https" {
		return errors.New("refusing a redirect from https to " + req.URL.Scheme)
	}
	if req.URL.Host != first.URL.Host {
		for _, h := range sensitiveHeaders {
			req.Header.Del(h)
		}
	}
	return nil
}

// RedactURL is raw without its query, fragment and credentials: enough to tell which resource a message is about,
// not enough to replay it. A string that does not parse comes back as "<unparsable url>".
func RedactURL(raw string) string {
	u, err := url.Parse(raw)
	if err != nil {
		return "<unparsable url>"
	}
	u.RawQuery, u.Fragment, u.RawFragment, u.User = "", "", "", nil
	return u.String()
}
