//! The same print fills a tile or sits on the right of a wide jacket.
use super::{FilterQuality, PixmapPaint, Sheet, TILE, Transform, corners};

pub(super) fn draw(p: &mut Sheet, role: &str, wide: bool, seed: u64) {
    let colors = match role {
        "分镜" | "分镜稿" => [0x262630, 0x727781],
        "演出本" | "文稿" => [0x222d43, 0x818da8],
        "诗译" => [0x533638, 0xc18d88],
        "试听记录" | "录音" => [0x2a141a, 0xae644c],
        "工程" | "镜头" => [0x282342, 0x5e5590],
        "光海" => [0x132328, 0x39554b],
        "代码" | "数据" => [0x132433, 0x315974],
        _ => [0x47313f, 0x9b6663],
    };
    if !wide {
        let s = TILE.0 as f32 / 400.;
        p.tr = Transform::from_row(s, 0., 0., s, 0., (TILE.1 as f32 - TILE.0 as f32) / 2.);
        print(p, role, seed);
        return;
    }
    let mut insert = Sheet::new((400, 400), Transform::identity());
    print(&mut insert, role, seed);
    corners(&mut insert.map, 10);
    let angle = match role {
        "演出本" | "文稿" => -6.,
        "工程" | "镜头" => 0.,
        _ => 7.,
    };
    p.gradient([-1., -1., 842., 422.], 0.59, &colors);
    p.tr =
        p.tr.pre_translate(641., 210.)
            .pre_rotate(angle)
            .pre_scale(0.82, 0.82)
            .pre_translate(-200., -200.);
    for (offset, opacity) in [(12., 0.12), (7., 0.18), (3., 0.3)] {
        p.rect([offset * 0.45, offset, 400., 400.], 0x0b1018, opacity)
    }
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    p.map
        .draw_pixmap(0, 0, insert.map.as_ref(), &paint, p.tr, None);
}

fn print(p: &mut Sheet, role: &str, seed: u64) {
    let phase = (seed % 321) as f32 / 100.;
    let frame = [-1., -1., 402., 402.];
    match role {
        "分镜" | "分镜稿" => storyboard(p),
        "工程" | "镜头" => {
            p.gradient(frame, 0.7, &[0x151329, 0x383259, 0x847ec7]);
            for i in 0..17 {
                for x in [7., 380.] {
                    p.rect([x, 10. + 24. * i as f32, 13., 14.], 0xd7d3f5, 0.82);
                }
            }
            for r in [133., 147.] {
                p.orbit([200., 200., r, r], 0., 0xf3e9ff, 2., 0.58);
            }
            p.line(&[[0., 200.], [400., 200.]], 0xe4dcff, 1.4, 0.5);
            p.line(&[[200., 0.], [200., 400.]], 0xe4dcff, 1.4, 0.5);
        }
        "演出本" | "诗译" | "文稿" => {
            let colors = match role {
                "诗译" => [0xd4a3a3, 0xeed9c8, 0xfbebca],
                "演出本" => [0xede7d3, 0xb5c5cf, 0x728797],
                _ => [
                    [0xf7ecdb, 0xe6dcc2, 0xc59d92],
                    [0xfcf4d8, 0xc4d8c2, 0x88a6a1],
                    [0xffefe2, 0xdbcddf, 0xab96b8],
                ][(seed % 3) as usize],
            };
            p.gradient(frame, 0.65, &colors);
            for i in 0..10 {
                let y = 50. + i as f32 * 32.;
                p.line(&[[58., y], [342., y]], 0x342838, 0.82, 0.28);
            }
            p.line(&[[110., 35.], [110., 370.]], 0x342838, 0.9, 0.2);
            if role == "诗译" {
                p.rect([274., 283., 29., 30.], 0xa93836, 0.92);
                for dx in [4., 13., 22.] {
                    p.rect([274. + dx, 288., 2.8, 20.], 0xffefcc, 0.92);
                }
                p.rect([279., 293., 10., 3.], 0xffefcc, 0.92);
                p.rect([288., 301., 10., 3.], 0xffefcc, 0.92);
            }
        }
        "试听记录" | "录音" => {
            let jacket = [0xb7634a, 0xa6687f, 0x7779aa][(seed % 3) as usize];
            p.gradient(frame, 0.9, &[0x73465d, 0xd9b2a1, 0xe0977d]);
            p.disc(256., 204., 175., 0x1c1924, 1.);
            for i in 0..34 {
                let r = 59. + 3.4 * i as f32;
                p.orbit([256., 204., r, r], 0., 0xa6929b, 1., 0.36);
            }
            p.disc(256., 204., 57., 0xdeb88b, 1.);
            p.disc(256., 204., 7., 0x231623, 1.);
            p.rect([-1., -1., 154., 402.], jacket, 1.);
            p.rect([151., 0., 2., 400.], 0xf6dfd0, 0.45);
            p.line(&[[16., 0.], [16., 400.]], 0x452f32, 1., 0.6);
        }
        "光海" => {
            p.gradient(frame, 0.2, &[0x09131a, 0x1d3a38, 0x476256]);
            for j in 0..26 {
                let t = j as f32;
                let path = (0..135)
                    .map(|k| {
                        let x = k as f32 * 3.;
                        let y = 130.
                            + 6.2 * t
                            + (x / 57. + t * 0.09 + phase * 0.24).sin()
                                * (x / 105. + 0.5).sin()
                                * 84.;
                        [x, y]
                    })
                    .collect::<Vec<_>>();
                p.line(&path, 0xc4efc6, 1.7, 0.25 + t * 0.024);
            }
            p.disc(263., 101., 30., 0xf1d890, 1.);
        }
        _ => {
            let colors = match role {
                "数据" | "代码" => [0x081a33, 0x334774, 0x5f89a1],
                "实验" => [0x201827, 0x623a5a, 0xd37e61],
                "来源" | "索引" => [0x132328, 0x41545a, 0xbdb579],
                _ => [0x302338, 0x886886, 0xe09a82],
            };
            p.gradient(frame, 0.5, &colors);
            for j in 0..31 {
                let t = j as f32;
                p.orbit(
                    [200., 200., t * 4. + 60., 180. - t * 4.],
                    -24. + t * 4. + phase * 29.,
                    0xf3e7cb,
                    1.35,
                    0.71,
                );
            }
        }
    }
}

fn storyboard(p: &mut Sheet) {
    p.gradient([-1., -1., 402., 402.], 0.8, &[0xb6c4dc, 0xdce3e5, 0xfaf3df]);
    let prev = p.tr;
    p.tr = prev.pre_rotate_at(-12., 180., 370.);
    p.rect([30., 111., 264., 348.], 0x728298, 0.5);
    p.rect([27., 104., 264., 348.], 0xfffbef, 1.);
    p.tr = prev.pre_rotate_at(9., 215., 200.);
    p.rect([102., 55., 244., 340.], 0x313043, 0.22);
    p.rect([96., 51., 244., 340.], 0xfaf6e9, 1.);
    p.rect([98., 51., 5., 340.], 0xd6cfbc, 1.);
    for i in 0..2 {
        let dy = i as f32 * 148.;
        p.rect([129., 79. + dy, 175., 87.], 0x6d8499, 1.);
        p.rect([135., 84. + dy, 163., 75.], 0xc9d0cf, 1.);
        p.disc(243. - 16. * i as f32, 111. + dy, 14., 0xf3ece0, 1.);
        p.polygon(
            &[
                [135., 133. + dy],
                [172., 117. + dy],
                [255., 152. + dy],
                [298., 135. + dy],
                [298., 159. + dy],
                [135., 159. + dy],
            ],
            0x73839a,
            1.,
        );
        p.rect([179. + 41. * i as f32, 83. + dy, 6., 79.], 0x536378, 1.);
        for line in 0..3 {
            p.rect(
                [
                    129.,
                    183. + dy + 11. * line as f32,
                    if line == 2 { 92. } else { 175. },
                    2.3,
                ],
                0xb2aba2,
                1.,
            );
        }
    }
    p.tr = prev;
}
