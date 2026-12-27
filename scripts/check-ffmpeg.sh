#!/usr/bin/env bash
# check-ffmpeg.sh FFMPEG FFPROBE — can this FFmpeg build play local media? Lists what is missing, then really decodes
# sample files and draws a subtitle, all in software. The samples are made by $GEN_FFMPEG (default: the system ffmpeg).
# A Windows build can be checked through wine: RUN=wine check-ffmpeg.sh ffmpeg.exe ffprobe.exe
set -uo pipefail
[ $# -eq 2 ] || { echo "usage: $0 FFMPEG FFPROBE" >&2; exit 2; }
FF=$1 FP=$2 GEN=${GEN_FFMPEG:-ffmpeg}
run() { ${RUN:-} "$@"; }
fail=0
miss() { echo "MISSING $1: $2"; fail=1; }

have() { # list-option kind names...
    local out name; out=$(run "$FF" -hide_banner "$1" 2>/dev/null | tr -d '\r') || { miss "$2" "(cannot list)"; return; }
    for name in "${@:3}"; do
        grep -qE "^[[:space:]]*([A-Z.|]{1,8}[[:space:]]+)?([a-z0-9_]+,)*${name}(,[a-z0-9_]+)*([[:space:]]|$)" <<<"$out" || miss "$2" "$name"
    done
}
have -decoders decoder h264 hevc vp8 vp9 libdav1d mpeg1video mpeg2video mpeg4 msmpeg4 wmv1 wmv2 wmv3 vc1 theora \
    prores mjpeg aac mp3 flac alac vorbis opus ac3 eac3 dca truehd wmav2 pcm_s16le pcm_s24le ape wavpack tta \
    srt ass webvtt mov_text pgssub dvdsub
have -demuxers demuxer mov matroska avi asf flv mpegts mpeg ogg wav flac aiff caf mp3 aac srt ass webvtt
have -filters filter atempo subtitles overlay fps tpad adelay setpts asetpts aresample scale avgblur

d=$(mktemp -d); trap 'rm -rf "$d"' EXIT
printf '1\n00:00:00,000 --> 00:00:02,000\nSUBTITLE CHECK\n' > "$d/s.srt"
gen() { "$GEN" -v error -y "$@" 2>/dev/null; }
v=(-f lavfi -i testsrc2=s=320x180:r=25:d=2) a=(-f lavfi -i sine=d=2)
sample() { # file encoder-args...
    local f=$d/$1; shift
    if ! gen "${v[@]}" "${a[@]}" "$@" "$f"; then echo "NOT TESTED ${f##*/}: $GEN cannot make it"; return; fi
    local out; out=$(cd "$d" && run "$FF" -v error -nostdin -i "${f##*/}" -f null - 2>&1) && [ -z "$out" ] ||
        miss decode "${f##*/}: $(head -1 <<<"$out")"
    out=$(cd "$d" && run "$FP" -v error -of json -show_streams -show_format "${f##*/}" 2>/dev/null)
    [[ $out == *'"codec_type"'* ]] || miss ffprobe "${f##*/}"
}
sample h264.mkv -c:v libx264 -c:a flac
sample hevc.mp4 -c:v libx265 -c:a aac
sample vp9.webm -c:v libvpx-vp9 -c:a libopus
sample av1.mp4 -c:v libsvtav1 -c:a aac
sample mpeg2.ts -c:v mpeg2video -c:a mp2
sample mpeg4.avi -c:v mpeg4 -c:a libmp3lame
sample wmv.wmv -c:v wmv2 -c:a wmav2
sample theora.ogv -c:v libtheora -c:a libvorbis

# A subtitle must change the picture.
if gen -f lavfi -i color=black:s=320x180:r=5:d=1 -c:v libx264 "$d/black.mp4"; then
    (cd "$d" && run "$FF" -v error -nostdin -i black.mp4 -vf subtitles=s.srt -frames:v 1 -f rawvideo -pix_fmt gray - \
        >drawn.raw 2>sub.log)
    [ -s "$d/drawn.raw" ] && [ "$(tr -d '\000-\100' <"$d/drawn.raw" | wc -c)" -gt 50 ] ||
        miss subtitles "nothing drawn: $(head -1 "$d/sub.log")"
fi

echo "GPU decoding offered (not required): $(run "$FF" -hide_banner -hwaccels 2>/dev/null | tail -n +2 | tr -d '\r' | xargs)"
[ $fail = 0 ] && echo PASS || echo FAIL
exit $fail
