use super::*;

/// Runs pairs through a field, one every 100 ms, and returns what `channel` (0 or 1) showed.
fn run_channel(pairs: &[(u8, u8)], channel: usize) -> Vec<(i64, i64, String, bool, bool)> {
    let (mut field, out) = (Field::default(), Captions::default());
    for (i, &(a, b)) in pairs.iter().enumerate() {
        if let Some(at) = field.pair(a, b) {
            out.show(at as u8, i as i64 * 100, field.channels[at].shown.blocks());
        }
    }
    let all = out.lock();
    all.get(&(channel as u8))
        .into_iter()
        .flatten()
        .map(|c| {
            (
                c.start_ms,
                c.end_ms,
                text_of(&c.blocks),
                italic(&c.blocks),
                top(&c.blocks),
            )
        })
        .collect()
}

fn text_of(blocks: &[Block]) -> String {
    blocks.iter().map(Block::text).collect::<Vec<_>>().join("\n")
}

fn italic(blocks: &[Block]) -> bool {
    blocks
        .iter()
        .flat_map(|b| b.lines.iter().flatten())
        .all(|r| r.style.italic || r.text.trim().is_empty())
}

fn top(blocks: &[Block]) -> bool {
    blocks.first().and_then(|b| b.vertical).is_some_and(|v| v.0)
}

fn run(pairs: &[(u8, u8)]) -> Vec<(i64, i64, String, bool, bool)> {
    run_channel(pairs, 0)
}

fn text(s: &str) -> Vec<(u8, u8)> {
    s.as_bytes()
        .chunks(2)
        .map(|c| (c[0], *c.get(1).unwrap_or(&0)))
        .collect()
}

const LOAD: (u8, u8) = (0x14, 0x20);
const SWAP: (u8, u8) = (0x14, 0x2f);
const CLEAR: (u8, u8) = (0x14, 0x2c);

#[test]
fn a_pop_on_caption_appears_at_once_with_its_lines_and_leaves() {
    // Controls are sent twice; rows 14 and 15; a music note and an extended letter.
    let mut p = vec![LOAD, LOAD, (0x14, 0x50), (0x14, 0x50), (0x11, 0x37), (0x11, 0x37)];
    p.extend(text(" die for u"));
    p.extend([(0x14, 0x70), (0x14, 0x70)]);
    p.extend(text("cafE"));
    p.extend([(0x12, 0x21), (0x12, 0x21)]);
    let swapped = p.len() as i64;
    p.extend([SWAP, SWAP]);
    let cleared = p.len() as i64;
    p.extend([CLEAR, CLEAR]);
    let shown = run(&p);
    assert_eq!(
        shown,
        [(
            swapped * 100,
            cleared * 100,
            "♪ die for u\ncafÉ".to_owned(),
            false,
            false
        )]
    );
}

#[test]
fn italics_and_the_top_of_the_picture_are_kept() {
    let mut p = vec![LOAD, (0x11, 0x4e)];
    p.extend(text("high"));
    p.push(SWAP);
    let shown = run(&p);
    assert_eq!((shown[0].2.as_str(), shown[0].3, shown[0].4), ("high", true, true));
}

#[test]
fn rolled_up_lines_move_up_and_the_oldest_goes() {
    let mut p = vec![(0x14, 0x25)];
    for line in ["one ", "two ", "six "] {
        p.extend([(0x14, 0x2d), (0x14, 0x70)]);
        p.extend(text(line));
    }
    assert_eq!(run(&p).last().map(|c| c.2.clone()).as_deref(), Some("two\nsix"));
}

#[test]
fn the_second_channel_is_its_own_and_the_text_service_is_not_captions() {
    // CC2's controls have bit 3 set.
    let mut p = vec![LOAD];
    p.extend([(0x1c, 0x20), (0x1c, 0x70)]);
    p.extend(text("two "));
    p.push((0x1c, 0x2f));
    p.push((0x14, 0x70));
    p.extend(text("one "));
    p.push(SWAP);
    assert_eq!(run_channel(&p, 0).last().map(|c| c.2.clone()).as_deref(), Some("one"));
    assert_eq!(run_channel(&p, 1).last().map(|c| c.2.clone()).as_deref(), Some("two"));
    let mut p = vec![(0x14, 0x2a)];
    p.extend(text("news"));
    p.push(SWAP);
    assert!(run(&p).iter().all(|c| !c.2.contains("news")));
}

#[test]
fn a_reread_part_of_the_video_is_not_listed_twice() {
    let c = Captions::default();
    let screen = |t: &str| vec![rich::markup([t])];
    c.show(0, 1000, screen("a"));
    c.show(0, 2000, screen("b"));
    c.rewind(1500);
    c.show(0, 2000, screen("b"));
    assert_eq!(c.lock()[&0].len(), 2);
    assert_eq!(c.at(0, 1200).map(|c| text_of(&c.blocks)).as_deref(), Some("a"));
    assert_eq!(c.at(0, 1700), None);
    assert_eq!(c.at(0, 9000).map(|c| text_of(&c.blocks)).as_deref(), Some("b"));
    assert_eq!(c.channels(), [0]);
    assert_eq!(
        (channel_name(2), channel_name(FIRST_SERVICE)),
        ("CC3".to_owned(), "Service 1".to_owned())
    );
}

#[test]
fn a_708_service_shows_its_window_when_told_to() {
    // Define window 0 (hidden, at the top, 2 rows of 32), write two lines with a note and an accent, show it, hide it.
    let block: &[u8] = &[
        0x98, 0x00, 0x05, 0x00, 0x01, 0x1f, 0x00, 0x90, 0x05, 0x80, b'H', b'i', 0x0d, 0x7f, 0xe9, 0x10, 0x35,
    ];
    let mut shown = Vec::new();
    let mut d = dtvcc::Dtvcc::default();
    let mut send = |block: &[u8], shown: &mut Vec<Option<(String, bool, bool)>>| {
        // A packet: its header, one block of service 1, padded to an even number of bytes.
        let mut packet = vec![0, 0x20 | block.len() as u8];
        packet.extend_from_slice(block);
        if packet.len() % 2 == 1 {
            packet.push(0);
        }
        packet[0] = (packet.len() / 2) as u8;
        for (i, pair) in packet.chunks(2).enumerate() {
            d.feed(i == 0, pair[0], pair[1], |service, screen| {
                assert_eq!(service, 1);
                shown.push((!screen.is_empty()).then(|| (text_of(&screen), italic(&screen), top(&screen))));
            });
        }
    };
    send(block, &mut shown);
    send(&[0x89, 0x01], &mut shown);
    send(&[0x8a, 0x01], &mut shown);
    assert_eq!(shown.last(), Some(&None));
    assert_eq!(shown[shown.len() - 2], Some(("Hi\n♪é•".to_owned(), true, true)));
}

/// An H.264 picture's caption message, as ATSC A/53 writes it.
fn sei(pairs: &[(u8, u8)]) -> Vec<u8> {
    let mut m = vec![
        0xb5,
        0x00,
        0x31,
        b'G',
        b'A',
        b'9',
        b'4',
        0x03,
        0x40 | pairs.len() as u8,
        0xff,
    ];
    for &(a, b) in pairs {
        m.extend([0xfc, a, b]);
    }
    m.push(0xff);
    let mut nal = vec![0x06, 4, m.len() as u8];
    nal.extend(m);
    nal.push(0x80);
    let mut out = (nal.len() as u32).to_be_bytes().to_vec();
    out.extend(nal);
    out
}

fn boxed(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32 + 8).to_be_bytes().to_vec();
    out.extend_from_slice(name);
    out.extend_from_slice(body);
    out
}

fn words(w: &[u32]) -> Vec<u8> {
    w.iter().flat_map(|w| w.to_be_bytes()).collect()
}

#[test]
fn captions_are_read_from_fragments_in_the_order_pictures_are_shown() {
    let mdhd = boxed(b"mdhd", &words(&[0, 0, 0, 1000, 0, 0]));
    let moov = boxed(b"moov", &boxed(b"trak", &boxed(b"mdia", &mdhd)));
    // Three pictures of 100 ms. The text is decoded last but shown second, before the swap.
    let samples = [sei(&[LOAD]), sei(&[SWAP]), sei(&text("hi"))];
    let shifts: [i32; 3] = [100, 200, 0];
    let trun = |offset: u32| {
        let mut b = words(&[0x0000_0a01, 3, offset]);
        for (s, shift) in samples.iter().zip(shifts) {
            b.extend(words(&[s.len() as u32, shift as u32]));
        }
        boxed(b"trun", &b)
    };
    let tfhd = boxed(b"tfhd", &words(&[0x0002_0008, 1, 100]));
    let tfdt = boxed(b"tfdt", &words(&[0, 5000]));
    let moof = |offset| {
        boxed(
            b"moof",
            &boxed(b"traf", &[tfhd.clone(), tfdt.clone(), trun(offset)].concat()),
        )
    };
    let offset = moof(0).len() as u32 + 8;
    let stream = [moov, moof(offset), boxed(b"mdat", &samples.concat())].concat();
    let (mut reader, out) = (Reader::default(), Captions::default());
    for piece in stream.chunks(7) {
        reader.feed(piece, 30_000, &out);
    }
    // LOAD at 0, "hi" at 100, SWAP at 200 ms after the run's start.
    let c = out.at(0, 30_200).expect("shown");
    assert_eq!((text_of(&c.blocks).as_str(), c.start_ms), ("hi", 30_200));
    assert_eq!(out.at(0, 30_100), None);
}

#[test]
fn colours_underline_background_flash_and_place_are_kept() {
    let mut field = Field::default();
    // Pop-on, row 2 indented 4, red underlined by a mid-row code, on a blue background, then flashing.
    let mut pairs = vec![LOAD, (0x11, 0x72)];
    pairs.extend(text("a "));
    pairs.push((0x11, 0x29));
    pairs.extend(text("red "));
    pairs.push((0x10, 0x24));
    pairs.push((0x14, 0x28));
    pairs.extend(text("on"));
    pairs.push(SWAP);
    for (a, b) in pairs {
        field.pair(a, b);
    }
    let blocks = field.channels[0].shown.blocks();
    assert_eq!(blocks.len(), 1);
    let b = &blocks[0];
    assert_eq!(
        (b.align, b.inset.is_some(), b.vertical.map(|v| v.0)),
        (Align::Left, true, Some(true))
    );
    let style = |t: &str| {
        b.lines[0]
            .iter()
            .find(|r| r.text.contains(t))
            .map(|r| r.style)
            .expect("run")
    };
    assert_eq!(style("a").colour, None);
    assert!(style("red").underline && style("red").colour == Some(0xff0000));
    assert_eq!(style("on").background, Some(0x0000_ffff));
    assert!(style("on").flash);
}

/// Puts caption pairs, one a picture, into an H.264 byte stream that has no reordered pictures.
fn with_captions(annexb: &[u8], at: &dyn Fn(usize) -> (u8, u8)) -> Vec<u8> {
    let starts: Vec<usize> = (0..annexb.len().saturating_sub(2))
        .filter(|&i| annexb[i..i + 3] == [0, 0, 1])
        .collect();
    let (mut out, mut frame) = (Vec::new(), 0);
    for (n, &start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(annexb.len());
        if matches!(annexb[start + 3] & 0x1f, 1 | 5) {
            let message = sei(&[at(frame)]);
            out.extend([0, 0, 0, 1]);
            // The same message, with the bytes that keep start codes out of it.
            for &b in &message[4..] {
                if b <= 3 && out.ends_with(&[0, 0]) {
                    out.push(3);
                }
                out.push(b);
            }
            frame += 1;
        }
        out.extend_from_slice(&annexb[start..end]);
    }
    out
}

#[test]
fn a_videos_own_captions_are_read_from_disk() {
    let keep = std::env::var_os("ADAM_CAPTION_SAMPLE").map(std::path::PathBuf::from);
    let temp = tempfile::tempdir().unwrap();
    let dir = keep.as_deref().unwrap_or(temp.path());
    let ffmpeg = |args: &[&str]| {
        std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y"])
            .args(args)
            .status()
            .is_ok_and(|s| s.success())
    };
    let (raw, with, file) = (
        dir.join("plain.h264"),
        dir.join("captioned.h264"),
        dir.join("Captions.mp4"),
    );
    let path = |p: &std::path::Path| p.to_str().unwrap().to_owned();
    let made = ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=c=0x203040:s=640x360:r=10:d=60",
        "-pix_fmt",
        "yuv420p",
        "-c:v",
        "libx264",
        "-bf",
        "0",
        "-f",
        "h264",
        &path(&raw),
    ]);
    if !made {
        eprintln!("skipped: no ffmpeg with libx264");
        return;
    }
    // A yellow line and an italic underlined one at the bottom, one in red on blue at the top; on from 4 s to 58 s.
    let mut pairs = vec![LOAD, (0x14, 0x4a)];
    pairs.extend(text("yellow words"));
    pairs.push((0x14, 0x6f));
    pairs.extend(text("italic lined"));
    pairs.push((0x11, 0x68));
    pairs.extend(text("top left "));
    pairs.push((0x10, 0x24));
    pairs.extend(text("on blue "));
    std::fs::write(
        &with,
        with_captions(&std::fs::read(&raw).unwrap(), &|frame| match frame {
            40 => SWAP,
            580 => CLEAR,
            f if f < pairs.len() => pairs[f],
            _ => (0, 0),
        }),
    )
    .unwrap();
    assert!(ffmpeg(&[
        "-r",
        "10",
        "-i",
        &path(&with),
        "-f",
        "lavfi",
        "-i",
        "sine=d=60",
        "-c:v",
        "copy",
        "-c:a",
        "aac",
        &path(&file)
    ]));

    let info = bad_apple_localmedia::probe::probe(&file).unwrap();
    let (mut remux, base_ms) = bad_apple_localmedia::captions_command(&file, &info).expect("H.264 carries captions");
    let bytes = remux.output().unwrap().stdout;
    let (mut reader, out) = (Reader::default(), Captions::default());
    reader.feed(&bytes, base_ms, &out);
    assert_eq!(out.channels(), [0]);
    let shown = out.at(0, 6000).expect("on at 6 s");
    assert_eq!(
        text_of(&shown.blocks),
        "top left on blue\nyellow words\nitalic lined",
        "{:#?}",
        shown.blocks
    );
    let top = &shown.blocks[0].lines[0];
    assert_eq!(
        (top[0].style.colour, top.last().unwrap().style.background),
        (Some(0xff0000), Some(0x0000_ffff))
    );
    assert_eq!(shown.blocks[1].lines[0][0].style.colour, Some(0xffff00));
    assert!(shown.blocks[1].lines[1][0].style.italic && shown.blocks[1].lines[1][0].style.underline);
}

#[test]
fn a_caption_track_beside_the_picture_is_read() {
    let track = |id: u32, entry: &[u8; 4]| {
        let tkhd = boxed(b"tkhd", &words(&[0, 0, 0, id]));
        let mdhd = boxed(b"mdhd", &words(&[0, 0, 0, 1000, 0, 0]));
        let mut table = words(&[0, 1]);
        table.extend(boxed(entry, &[]));
        let stbl = boxed(b"stbl", &boxed(b"stsd", &table));
        let mdia = [mdhd, boxed(b"minf", &stbl)].concat();
        boxed(b"trak", &[tkhd, boxed(b"mdia", &mdia)].concat())
    };
    let moov = boxed(b"moov", &[track(1, b"avc1"), track(2, b"c608")].concat());
    let picture = vec![0u8; 50];
    // One sample lasting a second, holding its pairs.
    let mut pairs = vec![LOAD];
    pairs.extend(text("hi"));
    pairs.push(SWAP);
    let cdat: Vec<u8> = pairs.iter().flat_map(|&(a, b)| [a, b]).collect();
    let captions = boxed(b"cdat", &cdat);
    let traf = |id: u32, offset: u32, len: usize| {
        let tfhd = boxed(b"tfhd", &words(&[0x0002_0008, id, 1000]));
        let tfdt = boxed(b"tfdt", &words(&[0, 5000]));
        let trun = boxed(b"trun", &words(&[0x0000_0201, 1, offset, len as u32]));
        boxed(b"traf", &[tfhd, tfdt, trun].concat())
    };
    let moof_of = |at: u32| {
        let trafs = [
            traf(1, at, picture.len()),
            traf(2, at + picture.len() as u32, captions.len()),
        ]
        .concat();
        boxed(b"moof", &trafs)
    };
    let moof = moof_of(moof_of(0).len() as u32 + 8);
    let stream = [
        moov,
        moof,
        boxed(b"mdat", &[picture.clone(), captions.clone()].concat()),
    ]
    .concat();
    let (mut reader, out) = (Reader::default(), Captions::default());
    for piece in stream.chunks(7) {
        reader.feed(piece, 0, &out);
    }
    assert_eq!(out.channels(), [0]);
    let c = out.at(0, 900).expect("shown");
    // The swap is the last of the pairs, so it takes effect late in the sample's second.
    assert_eq!(text_of(&c.blocks), "hi");
    assert_eq!(
        c.start_ms,
        i64::try_from(1000 * (pairs.len() - 1) / pairs.len()).unwrap()
    );
}
