//! Les calculs tapés dans la recherche du menu : « 12*(3+2) », « 2,5 + 1 », « 15% de » non.

/// Le résultat, si le texte est un calcul (au moins une opération entre deux nombres).
pub fn compute(text: &str) -> Option<String> {
    let clean: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).map(|c| match c {
        ',' => '.',
        'x' | 'X' | '×' => '*',
        '÷' | ':' => '/',
        c => c,
    }).collect();
    if !clean.iter().skip(1).any(|c| "+-*/^%".contains(*c)) || !clean.iter().all(|c| c.is_ascii_digit() || "+-*/^%().".contains(*c)) {
        return None;
    }
    let mut at = 0;
    let value = sum(&clean, &mut at, 0)?;
    if at != clean.len() || !value.is_finite() {
        return None;
    }
    // Dix chiffres après la virgule suffisent, sans les zéros inutiles.
    let mut out = format!("{value:.10}");
    out = out.trim_end_matches('0').trim_end_matches('.').to_string();
    Some(if out == "-0" { "0".into() } else { out.replace('.', ",") })
}

fn sum(t: &[char], at: &mut usize, depth: u32) -> Option<f64> {
    let mut value = product(t, at, depth)?;
    while let Some(&c @ ('+' | '-')) = t.get(*at) {
        *at += 1;
        let next = product(t, at, depth)?;
        value = if c == '+' { value + next } else { value - next };
    }
    Some(value)
}

fn product(t: &[char], at: &mut usize, depth: u32) -> Option<f64> {
    let mut value = signed(t, at, depth)?;
    while let Some(&c @ ('*' | '/' | '%')) = t.get(*at) {
        *at += 1;
        let next = signed(t, at, depth)?;
        value = match c {
            '*' => value * next,
            '/' => value / next,
            _ => value % next,
        };
    }
    Some(value)
}

fn signed(t: &[char], at: &mut usize, depth: u32) -> Option<f64> {
    // Une limite, pour qu'une ligne de parenthèses ne fasse pas tomber la barre.
    if depth > 40 {
        return None;
    }
    if t.get(*at) == Some(&'-') {
        *at += 1;
        return signed(t, at, depth + 1).map(|v| -v);
    }
    let base = if t.get(*at) == Some(&'(') {
        *at += 1;
        let v = sum(t, at, depth + 1)?;
        if t.get(*at) != Some(&')') {
            return None;
        }
        *at += 1;
        v
    } else {
        let from = *at;
        while t.get(*at).is_some_and(|c| c.is_ascii_digit() || *c == '.') {
            *at += 1;
        }
        t[from..*at].iter().collect::<String>().parse().ok()?
    };
    if t.get(*at) == Some(&'^') {
        *at += 1;
        return signed(t, at, depth + 1).map(|p| base.powf(p));
    }
    Some(base)
}

/// Le minuteur en cours : l'heure à laquelle il sonne. La barre l'affiche à la place de la date.
pub static ALARM: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Order {
    /// Minuteur, en minutes (0 l'arrête).
    Timer(u64),
    /// Éteindre le PC dans tant de minutes.
    Off(u64),
    KeepOn,
}

/// « minuteur 10 », « éteindre 30 », « annuler extinction ».
pub fn order(text: &str) -> Option<Order> {
    let text = text.trim().to_lowercase().replace('é', "e");
    let mut words = text.split_whitespace();
    let (verb, what, rest) = (words.next()?, words.next()?, words.next());
    if rest.is_some() {
        return None;
    }
    if verb == "annuler" && what == "extinction" {
        return Some(Order::KeepOn);
    }
    let minutes: u64 = what.trim_end_matches("min").parse().ok().filter(|&m| m <= 1440)?;
    match verb {
        "minuteur" | "timer" => Some(Order::Timer(minutes)),
        "eteindre" | "eteins" if minutes > 0 => Some(Order::Off(minutes)),
        _ => None,
    }
}

/// L'adresse d'une recherche internet.
pub fn web(query: &str) -> String {
    let mut out = String::from("https://www.google.com/search?q=");
    for b in query.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn calculs() {
        assert_eq!(compute("12*3").as_deref(), Some("36"));
        assert_eq!(compute("2 + 3 x (4-1)").as_deref(), Some("11"));
        assert_eq!(compute("2,5+1").as_deref(), Some("3,5"));
        assert_eq!(compute("0,1+0,2").as_deref(), Some("0,3"));
        assert_eq!(compute("2^10").as_deref(), Some("1024"));
        assert_eq!(compute("-5+2").as_deref(), Some("-3"));
    }

    #[test]
    fn pas_des_calculs() {
        for text in ["2024", "wallpaper-2", "1+", "(1+2", "1/0", "-5", "c:\\x", &"(".repeat(5000)] {
            assert_eq!(compute(text), None, "{text:.20}");
        }
    }

    #[test]
    fn ordres() {
        assert_eq!(order("minuteur 10"), Some(Order::Timer(10)));
        assert_eq!(order("Éteindre 30min"), Some(Order::Off(30)));
        assert_eq!(order("annuler extinction"), Some(Order::KeepOn));
        for text in ["minuteur", "eteindre 0", "eteindre 99999", "minuteur 10 secondes", "wallpaper 2"] {
            assert_eq!(order(text), None, "{text}");
        }
    }

    #[test]
    fn recherche_internet() {
        assert_eq!(web("été & chat"), "https://www.google.com/search?q=%C3%A9t%C3%A9+%26+chat");
    }
}
