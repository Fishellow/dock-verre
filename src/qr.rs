//! Un QR code pour une adresse courte : octets, correction « M », versions 1 à 6 (106 caractères).

/// (octets de données, octets de correction par bloc, blocs)
const SIZES: [(usize, usize, usize); 6] = [(16, 10, 1), (28, 16, 1), (44, 26, 1), (64, 18, 2), (86, 24, 2), (108, 16, 4)];

pub struct Code {
    pub side: usize,
    dark: Vec<bool>,
}

impl Code {
    pub fn dark(&self, x: usize, y: usize) -> bool {
        self.dark[y * self.side + x]
    }
}

/// Multiplication dans le corps à 256 éléments des QR codes.
fn times(a: u8, b: u8) -> u8 {
    let mut out = 0u16;
    for i in (0..8).rev() {
        out = (out << 1) ^ ((out >> 7) * 0x11D);
        out ^= ((b as u16 >> i) & 1) * a as u16;
    }
    out as u8
}

/// Les octets de correction de Reed-Solomon.
fn correction(data: &[u8], n: usize) -> Vec<u8> {
    let mut divisor = vec![0u8; n];
    divisor[n - 1] = 1;
    let mut root = 1u8;
    for _ in 0..n {
        for i in 0..n {
            divisor[i] = times(divisor[i], root);
            if i + 1 < n {
                divisor[i] ^= divisor[i + 1];
            }
        }
        root = times(root, 2);
    }
    let mut rest = vec![0u8; n];
    for &b in data {
        let factor = b ^ rest.remove(0);
        rest.push(0);
        for (r, d) in rest.iter_mut().zip(&divisor) {
            *r ^= times(*d, factor);
        }
    }
    rest
}

/// Les octets à dessiner, données et correction entremêlées.
fn codewords(text: &[u8], version: usize) -> Vec<u8> {
    let (size, ecc, blocks) = SIZES[version - 1];
    let mut bits: Vec<bool> = Vec::with_capacity(size * 8);
    let mut push = |value: u32, n: u32| bits.extend((0..n).rev().map(|i| (value >> i) & 1 == 1));
    push(0b0100, 4);
    push(text.len() as u32, 8);
    for &b in text {
        push(b as u32, 8);
    }
    let room = size * 8;
    bits.extend(std::iter::repeat(false).take((room - bits.len()).min(4)));
    bits.resize(bits.len().div_ceil(8) * 8, false);
    let mut data: Vec<u8> = bits.chunks(8).map(|c| c.iter().fold(0, |v, &b| (v << 1) | b as u8)).collect();
    for pad in [0xEC, 0x11].iter().cycle() {
        if data.len() == size {
            break;
        }
        data.push(*pad);
    }
    let each = size / blocks;
    let parts: Vec<&[u8]> = data.chunks(each).collect();
    let checks: Vec<Vec<u8>> = parts.iter().map(|p| correction(p, ecc)).collect();
    let mut out = Vec::new();
    for i in 0..each {
        out.extend(parts.iter().map(|p| p[i]));
    }
    for i in 0..ecc {
        out.extend(checks.iter().map(|c| c[i]));
    }
    out
}

struct Grid {
    side: usize,
    dark: Vec<bool>,
    /// case réservée au dessin fixe : les données la sautent
    fixed: Vec<bool>,
}

impl Grid {
    fn set(&mut self, x: usize, y: usize, on: bool) {
        self.dark[y * self.side + x] = on;
        self.fixed[y * self.side + x] = true;
    }

    fn format(&mut self, mask: u32) {
        // niveau M = 00, puis le masque ; 10 bits de contrôle
        let mut rest = mask;
        for _ in 0..10 {
            rest = (rest << 1) ^ ((rest >> 9) * 0x537);
        }
        let bits = ((mask << 10) | rest) ^ 0x5412;
        let bit = |i: u32| (bits >> i) & 1 == 1;
        let n = self.side;
        for i in 0..6 {
            self.set(8, i, bit(i as u32));
        }
        self.set(8, 7, bit(6));
        self.set(8, 8, bit(7));
        self.set(7, 8, bit(8));
        for i in 9..15 {
            self.set(14 - i, 8, bit(i as u32));
        }
        for i in 0..8 {
            self.set(n - 1 - i, 8, bit(i as u32));
        }
        for i in 8..15 {
            self.set(8, n - 15 + i, bit(i as u32));
        }
        self.set(8, n - 8, true);
    }
}

fn masked(mask: u32, x: usize, y: usize) -> bool {
    match mask {
        0 => (x + y) % 2 == 0,
        1 => y % 2 == 0,
        2 => x % 3 == 0,
        3 => (x + y) % 3 == 0,
        4 => (x / 3 + y / 2) % 2 == 0,
        5 => x * y % 2 + x * y % 3 == 0,
        6 => (x * y % 2 + x * y % 3) % 2 == 0,
        _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
    }
}

/// Plus le dessin a de grandes plages et de faux repères, moins il se lit bien.
fn penalty(dark: &[bool], n: usize) -> u32 {
    let mut score = 0;
    for turned in [false, true] {
        for a in 0..n {
            let at = |b: usize| dark[if turned { b * n + a } else { a * n + b }];
            let mut run = 1;
            for b in 1..n {
                if at(b) == at(b - 1) {
                    run += 1;
                    if run == 5 {
                        score += 3;
                    } else if run > 5 {
                        score += 1;
                    }
                } else {
                    run = 1;
                }
            }
            let finder = [true, false, true, true, true, false, true, false, false, false, false];
            for start in 0..n.saturating_sub(10) {
                if (0..11).all(|i| at(start + i) == finder[i]) || (0..11).all(|i| at(start + i) == finder[10 - i]) {
                    score += 40;
                }
            }
        }
    }
    for y in 0..n - 1 {
        for x in 0..n - 1 {
            let c = dark[y * n + x];
            if dark[y * n + x + 1] == c && dark[(y + 1) * n + x] == c && dark[(y + 1) * n + x + 1] == c {
                score += 3;
            }
        }
    }
    let black = dark.iter().filter(|&&d| d).count() * 100 / (n * n);
    score + (black.abs_diff(50) / 5) as u32 * 10
}

/// Rien si le texte est trop long pour la version 6.
pub fn encode(text: &str) -> Option<Code> {
    let bytes = text.as_bytes();
    let version = (1..=6).find(|&v| bytes.len() + 2 <= SIZES[v - 1].0)?;
    let n = 17 + 4 * version;
    let mut g = Grid { side: n, dark: vec![false; n * n], fixed: vec![false; n * n] };
    for i in 0..n {
        g.set(6, i, i % 2 == 0);
        g.set(i, 6, i % 2 == 0);
    }
    // les trois grands repères, avec leur marge blanche
    for (cx, cy) in [(3i32, 3i32), (n as i32 - 4, 3), (3, n as i32 - 4)] {
        for dy in -4..=4i32 {
            for dx in -4..=4i32 {
                let (x, y) = (cx + dx, cy + dy);
                if x >= 0 && y >= 0 && (x as usize) < n && (y as usize) < n {
                    let ring = dx.abs().max(dy.abs());
                    g.set(x as usize, y as usize, ring != 2 && ring != 4);
                }
            }
        }
    }
    if version > 1 {
        let c = n - 7;
        for dy in 0..5 {
            for dx in 0..5 {
                let ring = (dx as i32 - 2).abs().max((dy as i32 - 2).abs());
                g.set(c - 2 + dx, c - 2 + dy, ring != 1);
            }
        }
    }
    g.format(0);
    // les données, en serpentin depuis le coin bas droit, par colonnes de deux
    let words = codewords(bytes, version);
    let mut bit = 0;
    let mut right = n as i32 - 1;
    while right >= 1 {
        if right == 6 {
            right = 5;
        }
        let upward = (right + 1) & 2 == 0;
        for step in 0..n {
            let y = if upward { n - 1 - step } else { step };
            for x in [right as usize, right as usize - 1] {
                if !g.fixed[y * n + x] && bit < words.len() * 8 {
                    g.dark[y * n + x] = (words[bit / 8] >> (7 - bit % 8)) & 1 == 1;
                    bit += 1;
                }
            }
        }
        right -= 2;
    }
    let apply = |g: &mut Grid, mask: u32| {
        for y in 0..n {
            for x in 0..n {
                if !g.fixed[y * n + x] && masked(mask, x, y) {
                    g.dark[y * n + x] ^= true;
                }
            }
        }
    };
    let best = (0..8).min_by_key(|&m| {
        apply(&mut g, m);
        g.format(m);
        let score = penalty(&g.dark, n);
        apply(&mut g, m);
        score
    })?;
    apply(&mut g, best);
    g.format(best);
    Some(Code { side: n, dark: g.dark })
}

#[cfg(test)]
mod essais {
    use super::*;

    /// L'exemple de la norme : « HELLO WORLD » en 1-M donne ces dix octets de correction.
    #[test]
    fn correction_de_la_norme() {
        let data = [32, 91, 11, 120, 209, 114, 220, 77, 67, 64, 236, 17, 236, 17, 236, 17];
        assert_eq!(correction(&data, 10), [196, 35, 39, 119, 235, 215, 231, 226, 93, 23]);
    }

    #[test]
    fn tailles() {
        assert_eq!(encode("a").map(|c| c.side), Some(21));
        assert_eq!(encode(&"a".repeat(62)).map(|c| c.side), Some(33));
        assert!(encode(&"a".repeat(106)).is_some());
        assert!(encode(&"a".repeat(107)).is_none());
    }

    /// Images à relire avec un lecteur de QR code : `QR_DOSSIER=… cargo test … dessine_des_qr -- --ignored`.
    #[test]
    #[ignore]
    fn dessine_des_qr() {
        let folder = std::env::var("QR_DOSSIER").unwrap();
        let samples = ["a", "http://192.168.1.23:50123/0123456789abcdef", "http://192.168.100.100:65535/0123456789abcdef0123456789abcdef", &"x".repeat(106), &"Envoyer au téléphone ".repeat(4)];
        for (i, text) in samples.iter().enumerate() {
            let code = encode(text).unwrap();
            let (cell, edge) = (8, 4);
            let side = (code.side + 2 * edge) * cell;
            let pixels: Vec<u8> = (0..side * side)
                .map(|p| {
                    let (x, y) = ((p % side / cell) as i32 - edge as i32, (p / side / cell) as i32 - edge as i32);
                    let on = x >= 0 && y >= 0 && (x as usize) < code.side && (y as usize) < code.side && code.dark(x as usize, y as usize);
                    if on { 0 } else { 255 }
                })
                .collect();
            let file = std::fs::File::create(format!("{folder}/{i}.png")).unwrap();
            let mut png = png::Encoder::new(file, side as u32, side as u32);
            png.set_color(png::ColorType::Grayscale);
            png.set_depth(png::BitDepth::Eight);
            png.write_header().unwrap().write_image_data(&pixels).unwrap();
            std::fs::write(format!("{folder}/{i}.txt"), text).unwrap();
        }
    }
}
