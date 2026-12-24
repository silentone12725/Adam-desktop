package export

import "testing"

func TestEveryTemplateVariableIsSubstituted(t *testing.T) {
	v := templateVar{
		Codec: "alac", Ext: "m4a", Quality: "Lossless", Tag: "[E]", ReleaseDate: "2024-01-02",
		Isrc: "US1", SongID: "42", URLArtist: "the-band", Genre: "Pop", Year: 2024, DiscNumber: 2,
	}
	for tmpl, want := range map[string]string{
		"{codec}": "alac", "{ext}": "m4a", "{quality}": "Lossless", "{tag}": "[E]",
		"{release_date}": "2024-01-02", "{releasedate}": "2024-01-02", "{isrc}": "US1",
		"{id}": "42", "{song_id}": "42", "{url_artist}": "the-band", "{urlartist}": "the-band",
		"{genre}": "Pop", "{year}": "2024", "{disc}": "2", "{disc_number:02d}": "02",
	} {
		if tmpl != "{ext}" {
			want += ".m4a"
		} else {
			want = "m4a.m4a"
		}
		if got := renderTemplate(FilenameTemplate(tmpl), v); got != want {
			t.Errorf("%s = %q, want %q", tmpl, got, want)
		}
	}
}
