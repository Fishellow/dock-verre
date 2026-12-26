//! Outil de publication (il n'est pas dans le programme distribué).
//!   cargo run --release --example signer -- cle                 crée la clé, affiche la partie publique
//!   cargo run --release --example signer -- signer "texte"      affiche la signature du texte
//! La clé privée reste dans %USERPROFILE%\.dock-verre\cle-signature. Ne la mets jamais en ligne.
use ed25519_dalek::{Signer, SigningKey};
use std::path::PathBuf;

fn file() -> PathBuf {
    PathBuf::from(std::env::var("USERPROFILE").expect("USERPROFILE")).join(".dock-verre").join("cle-signature")
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn read() -> SigningKey {
    let text = std::fs::read_to_string(file()).expect("pas de clé : lance d'abord « cle »");
    let t = text.trim();
    let bytes: Vec<u8> = (0..t.len() / 2).map(|i| u8::from_str_radix(&t[i * 2..i * 2 + 2], 16).expect("clé abîmée")).collect();
    SigningKey::from_bytes(&bytes.try_into().expect("clé abîmée"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("cle") => {
            // On n'écrase jamais une clé : les programmes déjà distribués ne feraient plus confiance.
            if !file().exists() {
                let mut seed = [0u8; 32];
                getrandom::getrandom(&mut seed).expect("hasard");
                std::fs::create_dir_all(file().parent().unwrap()).unwrap();
                std::fs::write(file(), hex(&seed)).unwrap();
            }
            println!("{}", hex(read().verifying_key().as_bytes()));
        }
        Some("signer") => println!("{}", hex(&read().sign(args[1].as_bytes()).to_bytes())),
        _ => eprintln!("usage : signer cle | signer signer \"texte\""),
    }
}
