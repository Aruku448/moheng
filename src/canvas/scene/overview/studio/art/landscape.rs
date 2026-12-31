//! Coastal panorama. Only geometry and palette vary between editions.
use super::{Sequence, Sheet};

pub(super) fn draw(p: &mut Sheet, style: &str, wide: bool, rng: &mut Sequence) {
    let night = matches!(style, "星夜" | "夜景");
    let sky = match style {
        "星夜" | "夜景" => [0x0a1224, 0x142a49, 0x34578a, 0x609ac0, 0xabced6],
        "回顾" => [0x301528, 0x754064, 0xc26982, 0xff987a, 0xffe1a6],
        "构想" | "图像" => [0x182c2e, 0x2a666d, 0x81b6a8, 0xbcd1ac, 0xffeca6],
        _ => [0x22213f, 0x4c497e, 0x987ca1, 0xf6a080, 0xffdc9a],
    };
    let sun = if wide { 619. } else { 463. };
    p.gradient([-1., -1., 842., 262.], 0.055, &sky);
    p.gradient(
        [-1., 257., 842., 165.],
        0.,
        &[sky[3], sky[2], sky[1], sky[0]],
    );
    for _ in 0..105 {
        p.disc(
            rng.next() * 840.,
            rng.next() * 168.,
            0.3 + rng.next() * 0.75,
            0xfffaff,
            0.25 + 0.7 * rng.next(),
        );
    }
    let light = if night { 0xdef3ff } else { 0xffedce };
    let cy = if night { 124. } else { 191. };
    p.glow(
        sun,
        cy,
        if night { 80. } else { 198. },
        light,
        if night { 0.25 } else { 0.57 },
    );
    for j in 0..58 {
        let x = rng.next() * 980. - 120.;
        let y = 39. + rng.next() * 183.;
        let w = 38. + rng.next() * 193.;
        let h = rng.next() * 4.;
        let points = [
            [x, y],
            [x + w * 0.36, y - h],
            [x + w * 0.83, y - 2. - h],
            [x + w, y - 1.],
            [x + w * 0.27, y + 0.7],
        ];
        p.polygon(
            &points,
            if j % 3 != 0 { light } else { sky[1] },
            rng.next() * 0.22,
        );
    }
    p.disc(sun, cy, if night { 25. } else { 36. }, light, 1.);
    let phase = rng.next() * 3.;
    for (i, (color, alpha)) in [(sky[2], 0.62), (sky[1], 0.64), (sky[0], 0.8)]
        .into_iter()
        .enumerate()
    {
        let n = i as f32;
        let mut points = vec![[-2., 259.]];
        for i in 0..282 {
            let x = i as f32 * 3.;
            let t = ((x - sun).abs() / 210.).min(1.);
            let h = 12.
                + 10. * (x * 0.022 + n * 7.5).sin()
                + 8. * (x * 0.045 + n * 4. + phase).sin()
                + 14. * (x * 0.009 + n * 4.).cos()
                + 5. * (x * 0.09 + n * 8.).cos()
                + (2. - n) * 14.;
            points.push([
                x,
                252. + n * 2. - (h * (0.22 + 0.78 * t) + rng.next() * 2.).max(0.),
            ]);
        }
        points.push([842., 259.]);
        p.polygon(&points, color, alpha);
    }
    for j in 0..352 {
        let y = 259. + rng.next() * 160.;
        p.rect(
            [
                rng.next() * 830.,
                y,
                1. + rng.next() * 51.,
                0.3 + rng.next() * 1.1,
            ],
            if j % 3 == 0 { sky[0] } else { sky[3] },
            0.07 + rng.next() * 0.3,
        );
    }
    for _ in 0..178 {
        let h = rng.next().powf(1.8) * 155.;
        let x = sun + (rng.next() - 0.5) * (43. + h * 0.8) - 8.;
        p.rect(
            [
                x,
                259. + h,
                1. + rng.next() * (12. + h * 0.15),
                0.4 + rng.next() * 1.4,
            ],
            light,
            rng.next() * 0.84 * (1. - h / 190.),
        );
    }
    for _ in 0..86 {
        let x = rng.next() * 840.;
        if (x - sun).abs() > 115. {
            p.rect(
                [
                    x,
                    253. + rng.next() * 4.,
                    1. + rng.next() * 2.,
                    0.6 + rng.next() * 0.8,
                ],
                0xffe3a5,
                0.9,
            );
        }
    }
    if night {
        for angle in [-20., 20.] {
            p.orbit([sun, 125., 182., 50.], angle, 0xe8f0ff, 1.1, 0.75);
        }
        p.disc(sun - 128., 174., 6., 0xfff4ff, 1.);
    } else {
        wires(p);
    }
    if wide {
        let mut reflection = vec![[-1., -1.]];
        for i in 0..=32 {
            let t = i as f32 / 32.;
            reflection.push([359. - 273. * t * (1. - t), -1. + 422. * t]);
        }
        reflection.push([-1., 421.]);
        p.polygon(&reflection, 0x101020, 0.27);
    }
}

fn wires(p: &mut Sheet) {
    for (y, depth, w) in [
        (29., 41., 2.),
        (43., 42., 2.),
        (92., 38., 2.),
        (116., 33., 1.),
    ] {
        let path = (0..=90)
            .map(|n| {
                let x = n as f32 * 9.5;
                let t = x / 775.;
                [x, y + 4. * depth * t * (1. - t)]
            })
            .collect::<Vec<_>>();
        p.line(&path, 0x231f33, w, 0.89);
    }
    let pole = 0x181728;
    p.polygon(
        &[[731., -1.], [737., -1.], [747., 407.], [732., 407.]],
        pole,
        1.,
    );
    for y in [47., 106.] {
        p.line(&[[698., y], [790., y - 18.]], pole, 5., 1.);
        for x in [700., 712., 754., 779.] {
            p.rect([x, y - 10. - (x - 698.) * 0.196, 5., 10.], pole, 1.);
        }
    }
    p.line(&[[795., 137.], [735., 96.], [787., 36.]], pole, 2.4, 1.);
    p.line(&[[0., 379.], [842., 325.]], 0x171627, 9., 1.);
    p.line(&[[0., 376.], [842., 322.]], 0x493553, 2., 1.);
    for i in 0..7 {
        let x = 55. + i as f32 * 133.;
        p.rect([x, 378. - x * 0.064, 9., 100.], 0x171627, 1.);
    }
    p.polygon(
        &[[-1., 360.], [842., 393.], [842., 421.], [-1., 421.]],
        0x100f1d,
        1.,
    );
}
