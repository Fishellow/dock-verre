//! Claude qui agit depuis la barre : Claude Code (avec l'abonnement) travaille en arrière-plan.
//! Ce qui écrit ou lance quelque chose attend un clic sur « Autoriser » dans la discussion.

use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex};

/// Ce que Claude demande le droit de faire.
#[derive(Clone)]
pub struct Ask {
    pub id: String,
    pub title: String,
    pub detail: String,
    input: Value,
}

struct Run {
    child: Arc<Mutex<Child>>,
    input: Arc<Mutex<ChildStdin>>,
    asks: VecDeque<Ask>,
    /// « tout autoriser cette fois » : jusqu'à la fin de cette demande seulement
    trust: bool,
}

static RUNS: LazyLock<Mutex<HashMap<u64, Run>>> = LazyLock::new(Default::default);

/// Un mot à montrer au-dessus de la barre si la discussion est fermée.
pub static NOTICE: Mutex<Option<String>> = Mutex::new(None);

/// La demande en attente dans cette discussion.
pub fn waiting(talk: u64) -> Option<Ask> {
    RUNS.lock().unwrap().get(&talk).and_then(|r| r.asks.front().cloned())
}

fn send(input: &Arc<Mutex<ChildStdin>>, message: Value) {
    let mut pipe = input.lock().unwrap();
    let _ = writeln!(pipe, "{message}").and_then(|_| pipe.flush());
}

fn reply(input: &Arc<Mutex<ChildStdin>>, ask: &Ask, allow: bool) {
    let response = if allow {
        json!({"behavior": "allow", "updatedInput": ask.input})
    } else {
        json!({"behavior": "deny", "message": "La personne a refusé. Ne contourne pas ce refus : demande-lui quoi faire."})
    };
    send(input, json!({"type": "control_response", "response": {"subtype": "success", "request_id": ask.id, "response": response}}));
}

/// Le clic sur « Autoriser » ou « Refuser ».
pub fn answer(talk: u64, allow: bool, all: bool) {
    let mut runs = RUNS.lock().unwrap();
    let Some(run) = runs.get_mut(&talk) else { return };
    if all && allow {
        run.trust = true;
        while let Some(ask) = run.asks.pop_front() {
            reply(&run.input, &ask, true);
        }
    } else if let Some(ask) = run.asks.pop_front() {
        reply(&run.input, &ask, allow);
    }
}

pub fn stop(talk: u64) {
    if let Some(run) = RUNS.lock().unwrap().remove(&talk) {
        let mut child = run.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub fn stop_all() {
    let talks: Vec<u64> = RUNS.lock().unwrap().keys().copied().collect();
    talks.into_iter().for_each(stop);
}

/// Le dossier du code de la barre, quand elle tourne depuis celui-ci.
fn source() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let repo = exe.parent()?.parent()?;
    (repo.join("Cargo.toml").is_file() && repo.join("appliquer.ps1").is_file()).then(|| repo.to_path_buf())
}

fn instructions() -> String {
    let mut s = String::from(
        "Tu es Claude, dans la petite discussion de la barre des tâches « dock-verre », sur le PC Windows de la personne. \
         Réponds en français et tutoie. Toujours en style « caveman » (sauf si on te dit d'arrêter) : phrases très courtes, petits mots, zéro remplissage, pas de compliment, tu peux sauter les articles. \
         Exemple : « Bug trouvé. Texte trop long, passe sur champ. Moi corriger. » 1 à 3 phrases, 40 mots au plus. Le code et les commandes restent normaux. \
         Pour une liste : 3 points d'une ligne, pas plus. Pas de Markdown, pas de noms de fichiers ni de code sauf si on te les demande ; ne donne les détails que si on les réclame. Tu peux chercher, lire, modifier des fichiers et lancer des commandes. \
         La barre demande elle-même son accord avant ce qui écrit ou exécute : ne redemande pas en texte. \
         Fais seulement ce qui est demandé, ne supprime rien sans qu'on te l'ait demandé, et dis franchement ce que tu n'as pas pu vérifier.",
    );
    if let Some(repo) = source() {
        s.push_str(&format!(
            " Le code de cette barre (Rust) est dans « {} ». Pour l'améliorer : modifie le code, lance `cargo test --release --bin dock-verre`, \
             puis `cargo build --release`, et seulement si tout passe `powershell -NoProfile -ExecutionPolicy Bypass -File appliquer.ps1`, \
             qui remplace la barre et la relance une dizaine de secondes plus tard : écris ta réponse finale tout de suite après.",
            repo.display()
        ));
    }
    s
}

fn short(s: &str, n: usize) -> String {
    let line = s.lines().next().unwrap_or("");
    if line.chars().count() > n || s.lines().count() > 1 {
        format!("{}…", line.chars().take(n).collect::<String>())
    } else {
        line.to_string()
    }
}

fn file_of(input: &Value) -> String {
    let path = input["file_path"].as_str().or(input["path"].as_str()).unwrap_or("");
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}

/// La petite ligne grise qui montre ce que Claude est en train de faire.
fn doing(tool: &str, input: &Value) -> String {
    let text = |k: &str| short(input[k].as_str().unwrap_or(""), 44);
    match tool {
        "Read" => format!("Lit {}", file_of(input)),
        "Edit" | "NotebookEdit" => format!("Modifie {}", file_of(input)),
        "Write" => format!("Écrit {}", file_of(input)),
        "Grep" => format!("Cherche « {} »", text("pattern")),
        "Glob" => "Cherche des fichiers".into(),
        "Bash" | "PowerShell" => format!("Commande : {}", text("command")),
        "WebSearch" => format!("Cherche sur internet : {}", text("query")),
        "WebFetch" => "Lit une page web".into(),
        "Agent" | "Task" => "Lance un assistant".into(),
        other => other.to_string(),
    }
}

/// Le titre et le détail de la demande : ce que la personne autorise, en entier.
fn describe(tool: &str, input: &Value) -> (String, String) {
    let text = |k: &str| input[k].as_str().unwrap_or("").to_string();
    match tool {
        "Bash" | "PowerShell" => ("Lancer cette commande ?".into(), text("command")),
        "Write" => ("Écrire ce fichier ?".into(), format!("{}\n\n{}", text("file_path"), text("content"))),
        "Edit" => ("Modifier ce fichier ?".into(), format!("{}\n\n- {}\n+ {}", text("file_path"), text("old_string"), text("new_string"))),
        other => (format!("Utiliser « {other} » ?"), serde_json::to_string_pretty(input).unwrap_or_default()),
    }
}

/// Envoie un message à Claude pour cette discussion ; la suite arrive dans `chat`.
pub fn start(talk: u64, session: Option<String>, text: String, photos: Vec<PathBuf>) {
    stop(talk);
    let resumed = session.is_some();
    let mut args: Vec<String> = ["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--permission-prompt-tool", "stdio", "--permission-mode", "default", "--model", "sonnet", "--append-system-prompt"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    args.push(instructions());
    if let Some(id) = session {
        args.extend(["--resume".to_string(), id]);
    }
    let folder = source().or_else(|| std::env::var("USERPROFILE").ok().map(PathBuf::from)).unwrap_or_default();
    let spawned = Command::new(crate::claude::program())
        .args(&args)
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x0800_0000)
        .spawn();
    let Ok(mut child) = spawned else {
        return crate::chat::done(talk, Some("Claude Code est introuvable sur ce PC.".into()), resumed);
    };
    let (Some(stdin), Some(stdout), Some(mut stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else { return };
    let child = Arc::new(Mutex::new(child));
    let input = Arc::new(Mutex::new(stdin));
    RUNS.lock().unwrap().insert(talk, Run { child: child.clone(), input: input.clone(), asks: VecDeque::new(), trust: false });

    let mut content: Vec<Value> = photos.iter().filter_map(|p| crate::photos::block(p)).collect();
    content.push(json!({"type": "text", "text": text}));
    send(&input, json!({"type": "user", "message": {"role": "user", "content": content}}));

    std::thread::spawn(move || {
        let errors = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            s
        });
        let mut finished: Option<Option<String>> = None;
        let mut spoke = false;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(event) = serde_json::from_str::<Value>(&line) else { continue };
            match event["type"].as_str().unwrap_or("") {
                "system" if event["subtype"] == "init" => {
                    if let Some(id) = event["session_id"].as_str() {
                        crate::chat::session(talk, id);
                    }
                }
                "assistant" => {
                    for part in event["message"]["content"].as_array().into_iter().flatten() {
                        match part["type"].as_str().unwrap_or("") {
                            "text" => {
                                let said = part["text"].as_str().unwrap_or("").trim();
                                if !said.is_empty() {
                                    spoke = true;
                                    crate::chat::said(talk, said);
                                }
                            }
                            "tool_use" => crate::chat::did(talk, &doing(part["name"].as_str().unwrap_or(""), &part["input"])),
                            _ => {}
                        }
                    }
                }
                "control_request" => {
                    let request = &event["request"];
                    let id = event["request_id"].as_str().unwrap_or("").to_string();
                    let tool = request["tool_name"].as_str().unwrap_or("");
                    if request["subtype"] != "can_use_tool" || tool == "AskUserQuestion" {
                        let why = if tool == "AskUserQuestion" { "Pose ta question en texte normal." } else { "Non disponible ici." };
                        send(&input, json!({"type": "control_response", "response": {"subtype": "success", "request_id": id, "response": {"behavior": "deny", "message": why}}}));
                        continue;
                    }
                    let (title, detail) = describe(tool, &request["input"]);
                    let ask = Ask { id, title, detail, input: request["input"].clone() };
                    let mut runs = RUNS.lock().unwrap();
                    let Some(run) = runs.get_mut(&talk) else { break };
                    if run.trust {
                        reply(&run.input, &ask, true);
                    } else {
                        run.asks.push_back(ask);
                        *NOTICE.lock().unwrap() = Some("Claude attend ton accord : clique sur sa bulle".into());
                    }
                }
                "result" => {
                    let failed = event["is_error"] == true || event["subtype"] != "success";
                    let why = event["result"].as_str().unwrap_or("").to_string();
                    finished = Some(failed.then(|| crate::claude::reason(&why)));
                    break;
                }
                _ => {}
            }
        }
        // Arrêté à la main : la discussion est déjà à jour.
        let still_running = RUNS.lock().unwrap().get(&talk).is_some_and(|r| Arc::ptr_eq(&r.child, &child));
        if !still_running {
            return;
        }
        let problem = match finished {
            Some(problem) => problem,
            None => Some(crate::claude::reason(&errors.join().unwrap_or_default())),
        };
        stop(talk);
        if problem.is_none() && spoke {
            *NOTICE.lock().unwrap() = Some("Claude a fini".into());
        }
        crate::chat::done(talk, problem, resumed);
    });
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn on_voit_tout_ce_qu_on_autorise() {
        let (title, detail) = describe("Bash", &json!({"command": "echo a\necho b"}));
        assert!(title.contains("commande") && detail.contains("echo b"));
        assert_eq!(doing("Edit", &json!({"file_path": "C:\\a\\chat.rs"})), "Modifie chat.rs");
        assert!(doing("Bash", &json!({"command": "cargo build\nrm x"})).ends_with('…'));
    }
}
