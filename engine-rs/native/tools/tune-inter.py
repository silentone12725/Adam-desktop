#!/usr/bin/env python3
"""Builds the app's bundled faces ("Adam Inter" / "Adam Inter Display") from the stock Inter release (SIL OFL 1.1, no reserved
font name), tuned to sit where SF Pro sits: the same cap height, the same line box and the same average advance width per
weight. Run it only to regenerate assets/fonts; the stock fonts are the input, SF Pro is only measured (a ratio per weight),
nothing of it is copied.

    python3 tune-inter.py <stock Inter otf dir> <SF Pro otf dir> <out dir>
"""
import sys
from fontTools.ttLib import TTFont
from fontTools.pens.t2CharStringPen import T2CharStringPen
from fontTools.pens.transformPen import TransformPen

TEXT = "Apple Music Home Top Picks for You Recently Played New Releases Bollywood Chill 0123456789 Search Library Playlists Songs Artists Albums"
WEIGHTS = [("Regular", "Regular", 400), ("Medium", "Medium", 500), ("SemiBold", "Semibold", 600), ("Bold", "Bold", 700)]
CUTS = [("Inter", "SF-Pro-Text", "Adam Inter"), ("InterDisplay", "SF-Pro-Display", "Adam Inter Display")]


def mean_advance(f, cap_scale=1.0):
    cm, hm, upm = f.getBestCmap(), f["hmtx"], f["head"].unitsPerEm
    return sum(hm[cm[ord(c)]][0] for c in TEXT if ord(c) in cm) / upm / len(TEXT) * cap_scale


def tune(inter, sf, family, style, weight, out):
    f, ref = TTFont(inter), TTFont(sf)
    upm = f["head"].unitsPerEm
    # Scale so the capital height matches, then add the tracking that makes the average advance match.
    s = ref["OS/2"].sCapHeight / f["OS/2"].sCapHeight
    # Inter's kerning pulls pairs closer than a plain sum of advances says, so measured on real strings the plain sum runs
    # about 8 units (of 2048) wide: take that off.
    track = (mean_advance(ref) - mean_advance(f, s)) * upm - 8  # font units added to every advance
    gs, hm = f.getGlyphSet(), f["hmtx"]
    top = f["CFF "].cff.topDictIndex[0]
    private, subrs = top.Private, top.GlobalSubrs
    for name in f.getGlyphOrder():
        adv, lsb = hm[name]
        spaced = adv >= 100  # marks and other near-zero advances keep theirs, only scaled
        new_adv = max(0, round(adv * s + (track if spaced else 0)))
        dx = (new_adv - adv * s) / 2 if spaced else 0
        pen = T2CharStringPen(new_adv, gs)
        gs[name].draw(TransformPen(pen, (s, 0, 0, s, dx, 0)))
        top.CharStrings[name] = pen.getCharString(private, subrs)
        hm[name] = (new_adv, round(lsb * s + dx))
    # SF Pro's line box, in this font's units.
    k = upm / ref["head"].unitsPerEm
    asc, desc = round(ref["hhea"].ascent * k), round(ref["hhea"].descent * k)
    f["hhea"].ascent, f["hhea"].descent, f["hhea"].lineGap = asc, desc, 0
    o = f["OS/2"]
    o.sTypoAscender, o.sTypoDescender, o.sTypoLineGap = asc, desc, 0
    o.usWinAscent, o.usWinDescent = asc, -desc
    o.sCapHeight, o.sxHeight = round(o.sCapHeight * s), round(o.sxHeight * s)
    o.usWeightClass = weight
    for rec in list(f["name"].names):
        if rec.nameID in (1, 2, 3, 4, 6, 16, 17, 21, 22, 25):
            f["name"].removeNames(nameID=rec.nameID)
    nm = f["name"]
    for pid, eid, lid in ((3, 1, 0x409), (1, 0, 0)):
        nm.setName(family, 1, pid, eid, lid)
        nm.setName(style, 2, pid, eid, lid)
        nm.setName(f"{family} {style}", 4, pid, eid, lid)
        nm.setName(f"{family.replace(' ', '')}-{style}", 6, pid, eid, lid)
        nm.setName(family, 16, pid, eid, lid)
        nm.setName(style, 17, pid, eid, lid)
    f.save(out)
    print(f"{out}: scale {s:.4f}, tracking {track:+.1f}/{upm}")


if __name__ == "__main__":
    src, sfdir, dst = sys.argv[1:4]
    for stock, sfp, family in CUTS:
        for iw, sw, weight in WEIGHTS:
            tune(f"{src}/{stock}-{iw}.otf", f"{sfdir}/{sfp}-{sw}.otf", family, iw, weight, f"{dst}/{family.replace(' ', '')}-{iw}.otf")
