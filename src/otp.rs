//! Trouver dans un mail le code de connexion à recopier.

/// Les mots qui annoncent un code.
const HINTS: [&str; 16] = [
    "code", "verification", "vérification", "verify", "vérifi", "otp", "one-time", "usage unique", "sécurité", "security", "connexion", "sign in", "sign-in", "log in", "login", "authentif",
];

/// Au-delà, le nombre n'a sans doute rien à voir avec l'annonce.
const FAR: usize = 14;

struct Word<'a> {
    text: &'a str,
    hint: bool,
}

fn digits(t: &str) -> bool {
    !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())
}

/// Le code, si ce mail en donne un.
pub fn find(subject: &str, body: &str) -> Option<String> {
    let text: String = format!("{subject}\n\n{body}").chars().take(6000).collect();
    let words: Vec<Word> = text
        .split_whitespace()
        .map(|w| {
            let text = w.trim_matches(|c: char| !c.is_alphanumeric() && !"€$%".contains(c));
            let low = w.to_lowercase();
            Word { text, hint: HINTS.iter().any(|h| low.contains(h)) }
        })
        .collect();
    // « usage unique » et « sign in » tiennent sur deux mots.
    let low = text.to_lowercase();
    if !HINTS.iter().any(|h| low.contains(h)) {
        return None;
    }
    let title = subject.split_whitespace().count();
    let mut best: Option<(usize, String)> = None;
    let mut i = 0;
    while i < words.len() {
        let t = words[i].text;
        let at = i;
        let mut code = None;
        // « G-123456 », « 123-456 », « 123 456 »
        if let Some(rest) = t.strip_prefix("G-").filter(|r| digits(r) && (4..=8).contains(&r.len())) {
            code = Some(rest.to_string());
        } else if t.len() == 7 && t.as_bytes()[3] == b'-' && digits(&t[..3]) && digits(&t[4..]) {
            code = Some(format!("{}{}", &t[..3], &t[4..]));
        } else if digits(t) && t.len() == 3 && words.get(i + 1).is_some_and(|n| digits(n.text) && n.text.len() == 3) && !words.get(i + 2).is_some_and(|n| digits(n.text)) {
            code = Some(format!("{t}{}", words[i + 1].text));
            i += 1;
        } else if digits(t) && (4..=8).contains(&t.len()) {
            let year = t.len() == 4 && (t.starts_with("19") || t.starts_with("20"));
            if !year {
                code = Some(t.to_string());
            }
        } else if (5..=8).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) && t.bytes().any(|b| b.is_ascii_digit()) && t.bytes().any(|b| b.is_ascii_uppercase()) {
            code = Some(t.to_string());
        }
        i += 1;
        let Some(code) = code else { continue };
        let before = at.checked_sub(1).map(|p| words[p].text.to_lowercase()).unwrap_or_default();
        if ["n°", "commande", "order", "facture", "postal", "client"].contains(&before.as_str()) {
            continue;
        }
        let Some(mut distance) = words.iter().enumerate().filter(|(_, w)| w.hint).map(|(p, _)| p.abs_diff(at)).min() else { continue };
        if distance > FAR {
            continue;
        }
        // Dans l'objet du mail, c'est presque sûrement lui.
        if at >= title {
            distance += 4;
        }
        if best.as_ref().is_none_or(|b| distance < b.0) {
            best = Some((distance, code));
        }
    }
    best.map(|b| b.1)
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn les_codes_courants() {
        assert_eq!(find("Your Discord verification code is 482913", ""), Some("482913".into()));
        assert_eq!(find("Google", "G-583021 is your Google verification code."), Some("583021".into()));
        assert_eq!(find("Steam Guard", "Voici le code dont vous avez besoin pour vous connecter :\n\nR7K9Q\n"), Some("R7K9Q".into()));
        assert_eq!(find("Connexion", "Votre code : 123 456. Il expire dans 10 minutes."), Some("123456".into()));
        assert_eq!(find("Ton code de sécurité", "Saisis 9041 dans l'application. © 2026"), Some("9041".into()));
        assert_eq!(find("Sign in", "Use this code to sign in:\n 771-204"), Some("771204".into()));
    }

    #[test]
    fn pas_un_code() {
        for (subject, body) in [
            ("Soldes d'hiver", "Jusqu'à -50% le 31/12, dès 49,99€. Réf 483920."),
            ("Votre commande", "La commande n° 483920 part demain."),
            ("Sécurité", "Depuis 2026 nos conditions changent. Lisez-les sur https://exemple.fr/483920"),
            ("Code promo", "Appelez le 01 23 45 67 89."),
        ] {
            assert_eq!(find(subject, body), None, "{subject}");
        }
    }
}
