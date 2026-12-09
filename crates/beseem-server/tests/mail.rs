//! The mailbox connector against a local fake of an IMAP and an SMTP server.

mod common;

use base64::Engine;
use beseem_core::*;
use beseem_server::connectors::service::CallRequest;
use beseem_server::services::mail::MailInput;
use common::*;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const ADDRESS: &str = "compta@exemple.fr";
const PASSWORD: &str = "abcdefghijklmnop";

#[derive(Default)]
struct Fake {
    password: String,
    /// The mailbox's address (empty: ADDRESS).
    address: String,
    gmail: bool,
    searches: Vec<String>,
    examined: Vec<String>,
    appended: Vec<(String, String)>,
    smtp_auth: Vec<String>,
    recipients: Vec<String>,
    sent: Vec<String>,
    /// E-mails that arrived after 41 and 42 (connector events).
    arrived: Vec<u32>,
}
type Shared = Arc<Mutex<Fake>>;

const INVOICE: &str = "From: Anne Martin <anne@fournisseur.fr>\r\nTo: compta@exemple.fr\r\nSubject: Facture F-118\r\nDate: Tue, 24 Nov 2026 09:12:00 +0100\r\nMessage-ID: <f118@fournisseur.fr>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n--b1\r\nContent-Type: text/html; charset=UTF-8\r\n\r\n<p>Montant&nbsp;: 1 240 €</p><script>steal()</script>\r\n--b1\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"facture.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0=\r\n--b1--\r\n";
const MEETING: &str = "From: paul@exemple.fr\r\nTo: compta@exemple.fr\r\nSubject: =?UTF-8?B?UsOpdW5pb24=?=\r\nDate: Mon, 23 Nov 2026 08:00:00 +0100\r\nMessage-ID: <r1@exemple.fr>\r\n\r\nDemain 10h.\r\n";

const NEW_INVOICE: &str = "From: Anne Martin <anne@fournisseur.fr>\r\nTo: compta@exemple.fr\r\nSubject: Facture F-119\r\nDate: Wed, 25 Nov 2026 09:00:00 +0100\r\nMessage-ID: <f119@fournisseur.fr>\r\n\r\nMontant : 80 €\r\n";

fn message(uid: u32) -> &'static str {
    match uid {
        42 => INVOICE,
        43 => NEW_INVOICE,
        _ => MEETING,
    }
}

fn header_of(raw: &str) -> &str {
    &raw[..raw.find("\r\n\r\n").map(|i| i + 4).unwrap_or(raw.len())]
}

/// An IMAP server that knows two e-mails (UID 41 and 42) in an inbox of UIDVALIDITY 7.
async fn imap_server(fake: Shared) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let fake = fake.clone();
            tokio::spawn(async move {
                let (read, mut write) = socket.into_split();
                let mut read = BufReader::new(read);
                write.write_all(b"* OK fake IMAP ready\r\n").await.unwrap();
                let mut line = String::new();
                loop {
                    line.clear();
                    if read.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let text = line.trim_end().to_string();
                    let (tag, command) = text.split_once(' ').unwrap_or((&text, ""));
                    let upper = command.to_uppercase();
                    let mut out = String::new();
                    if upper.starts_with("CAPABILITY") {
                        let gmail = if fake.lock().unwrap().gmail { " X-GM-EXT-1" } else { "" };
                        out.push_str(&format!("* CAPABILITY IMAP4rev1{gmail}\r\n{tag} OK done\r\n"));
                    } else if upper.starts_with("AUTHENTICATE XOAUTH2") {
                        write.write_all(b"+ \r\n").await.unwrap();
                        let mut answer = String::new();
                        read.read_line(&mut answer).await.unwrap();
                        let given = base64::engine::general_purpose::STANDARD.decode(answer.trim()).unwrap_or_default();
                        let expected = format!("user={ADDRESS}\x01auth=Bearer {}\x01\x01", fake.lock().unwrap().password);
                        out.push_str(&if given == expected.as_bytes() { format!("{tag} OK authenticated\r\n") } else { format!("{tag} NO [AUTHENTICATIONFAILED] Invalid token\r\n") });
                    } else if upper.starts_with("LOGIN") {
                        let expected = {
                            let fake = fake.lock().unwrap();
                            let address = if fake.address.is_empty() { ADDRESS } else { fake.address.as_str() };
                            format!("LOGIN \"{address}\" \"{}\"", fake.password)
                        };
                        out.push_str(&if command == expected { format!("{tag} OK logged in\r\n") } else { format!("{tag} NO [AUTHENTICATIONFAILED] Invalid credentials\r\n") });
                    } else if upper.starts_with("LIST") {
                        out.push_str("* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n* LIST (\\HasNoChildren \\Drafts) \"/\" \"Brouillons\"\r\n* LIST (\\HasNoChildren \\Sent) \"/\" \"Envoyes\"\r\n");
                        out.push_str(&format!("{tag} OK done\r\n"));
                    } else if upper.starts_with("EXAMINE") {
                        fake.lock().unwrap().examined.push(command["EXAMINE ".len()..].trim_matches('"').to_string());
                        let next = fake.lock().unwrap().arrived.iter().max().copied().unwrap_or(42) + 1;
                        out.push_str(&format!("* 2 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n* OK [UIDNEXT {next}] ok\r\n{tag} OK [READ-ONLY] done\r\n"));
                    } else if upper.starts_with("UID SEARCH") {
                        let mut search = command["UID SEARCH ".len()..].to_string();
                        // A literal: "go on", then its bytes and the rest of the command.
                        while search.ends_with('}') {
                            write.write_all(b"+ go on\r\n").await.unwrap();
                            let mut rest = String::new();
                            read.read_line(&mut rest).await.unwrap();
                            search = format!("{search}|{}", rest.trim_end());
                        }
                        let refuse = search.contains("REFUSE");
                        // "UID n:*": the inbox's UIDs from n, or its last one when none is newer.
                        let range = search.strip_prefix("UID ").and_then(|r| r.strip_suffix(":*")).and_then(|n| n.parse::<u32>().ok());
                        let found = match range {
                            Some(from) => {
                                let mut all = vec![41, 42];
                                all.extend(fake.lock().unwrap().arrived.iter().copied());
                                let newer: Vec<String> = all.iter().filter(|u| **u >= from).map(u32::to_string).collect();
                                if newer.is_empty() { all.last().unwrap().to_string() } else { newer.join(" ") }
                            }
                            None => "41 42".into(),
                        };
                        fake.lock().unwrap().searches.push(search);
                        out.push_str(&if refuse { format!("{tag} NO [CANNOT] search refused\r\n") } else { format!("* SEARCH {found}\r\n{tag} OK done\r\n") });
                    } else if upper.starts_with("UID FETCH") {
                        let rest = &command["UID FETCH ".len()..];
                        let (set, query) = rest.split_once(' ').unwrap();
                        for (n, uid) in set.split(',').filter_map(|u| u.parse::<u32>().ok()).enumerate() {
                            let raw = message(uid);
                            let (section, data) = if query.contains("HEADER") { ("BODY[HEADER]", header_of(raw)) } else { ("BODY[]<0>", raw) };
                            let flags = if uid == 42 { "" } else { "\\Seen" };
                            out.push_str(&format!("* {} FETCH (UID {uid} FLAGS ({flags}) {section} {{{}}}\r\n{data})\r\n", n + 1, data.len()));
                        }
                        out.push_str(&format!("{tag} OK done\r\n"));
                    } else if upper.starts_with("APPEND") {
                        let folder = command.split('"').nth(1).unwrap_or_default().to_string();
                        let size: usize = command.rsplit('{').next().unwrap().trim_end_matches('}').parse().unwrap();
                        write.write_all(b"+ go ahead\r\n").await.unwrap();
                        let mut data = vec![0u8; size + 2];
                        read.read_exact(&mut data).await.unwrap();
                        data.truncate(size);
                        fake.lock().unwrap().appended.push((folder, String::from_utf8(data).unwrap()));
                        out.push_str(&format!("{tag} OK appended\r\n"));
                    } else if upper.starts_with("LOGOUT") {
                        out.push_str(&format!("* BYE\r\n{tag} OK bye\r\n"));
                        write.write_all(out.as_bytes()).await.unwrap();
                        return;
                    } else {
                        out.push_str(&format!("{tag} BAD unknown\r\n"));
                    }
                    write.write_all(out.as_bytes()).await.unwrap();
                }
            });
        }
    });
    port
}

/// An SMTP server that checks AUTH PLAIN and keeps what it was asked to send.
async fn smtp_server(fake: Shared) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let fake = fake.clone();
            tokio::spawn(async move {
                let (read, mut write) = socket.into_split();
                let mut read = BufReader::new(read);
                write.write_all(b"220 fake SMTP\r\n").await.unwrap();
                let mut line = String::new();
                loop {
                    line.clear();
                    if read.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let upper = line.to_uppercase();
                    let answer = if upper.starts_with("EHLO") {
                        "250-fake\r\n250 AUTH PLAIN XOAUTH2\r\n".to_string()
                    } else if upper.starts_with("AUTH XOAUTH2") {
                        let given = base64::engine::general_purpose::STANDARD.decode(line.trim_end()["AUTH XOAUTH2 ".len()..].trim()).unwrap_or_default();
                        let mut fake = fake.lock().unwrap();
                        let expected = format!("user={ADDRESS}\x01auth=Bearer {}\x01\x01", fake.password);
                        fake.smtp_auth.push(String::from_utf8_lossy(&given).to_string());
                        if given == expected.as_bytes() { "235 ok\r\n".into() } else { "535 5.7.3 Authentication unsuccessful\r\n".into() }
                    } else if upper.starts_with("AUTH PLAIN") {
                        let given = base64::engine::general_purpose::STANDARD.decode(line.trim_end()["AUTH PLAIN ".len()..].trim()).unwrap();
                        let given = String::from_utf8_lossy(&given).to_string();
                        let mut fake = fake.lock().unwrap();
                        fake.smtp_auth.push(given.clone());
                        let address = if fake.address.is_empty() { ADDRESS } else { fake.address.as_str() };
                        if given == format!("\0{address}\0{}", fake.password) { "235 ok\r\n".into() } else { "535 5.7.8 Bad credentials\r\n".into() }
                    } else if upper.starts_with("MAIL FROM") {
                        "250 ok\r\n".into()
                    } else if upper.starts_with("RCPT TO") {
                        fake.lock().unwrap().recipients.push(line.trim_end()["RCPT TO:".len()..].to_string());
                        "250 ok\r\n".into()
                    } else if upper.starts_with("DATA") {
                        write.write_all(b"354 go\r\n").await.unwrap();
                        let mut data = String::new();
                        loop {
                            let mut part = String::new();
                            read.read_line(&mut part).await.unwrap();
                            if part == ".\r\n" {
                                break;
                            }
                            data.push_str(&part);
                        }
                        fake.lock().unwrap().sent.push(data);
                        "250 queued\r\n".into()
                    } else if upper.starts_with("QUIT") {
                        write.write_all(b"221 bye\r\n").await.unwrap();
                        return;
                    } else {
                        "250 ok\r\n".into()
                    };
                    write.write_all(answer.as_bytes()).await.unwrap();
                }
            });
        }
    });
    port
}

fn mailbox(password: &str, imap: u16, smtp: u16) -> MailInput {
    MailInput {
        address: ADDRESS.into(),
        password: password.into(),
        imap_host: Some("127.0.0.1".into()),
        imap_port: Some(imap),
        smtp_host: Some("127.0.0.1".into()),
        smtp_port: Some(smtp),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mailbox_connects_with_an_app_password_and_runs_its_actions_without_showing_it() {
    let fake: Shared = Arc::new(Mutex::new(Fake { password: PASSWORD.into(), ..Default::default() }));
    let (imap, smtp) = (imap_server(fake.clone()).await, smtp_server(fake.clone()).await);
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Compta").await;
    let service = h.app.connectors.clone();

    // A wrong password is refused before anything is kept.
    let refused = service.mail_connect(&ws, &mailbox("wrong", imap, smtp), None).await.unwrap_err();
    assert_eq!(refused.to_string(), "mail_refused");
    assert!(service.for_workspace(&ws).is_empty());

    // Google shows app passwords in groups of four: the spaces do not count.
    let connector = service.mail_connect(&ws, &mailbox("abcd efgh ijkl mnop", imap, smtp), None).await.unwrap();
    let account = connector.service.clone().unwrap();
    assert_eq!((account.provider, account.account.as_str(), account.products.clone()), (ServiceProvider::Mail, ADDRESS, vec!["mail".to_string()]));
    let ids: Vec<&str> = connector.manifest.actions.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["mail_search", "mail_read", "mail_links", "mail_draft", "mail_send"]);

    let call = |action: &str, input: Value| {
        service.call(CallRequest {
            connector_id: connector.id.clone(),
            workspace_id: ws.clone(),
            action_id: action.into(),
            input,
            caller: "view:v".into(),
            idempotency_key: None,
            repair_in: Some("v".into()),
        })
    };

    // Searching: Gmail-style words become IMAP criteria; latest first.
    let found = call("mail_search", json!({ "query": "from:anne is:unread" })).await.unwrap();
    let mails = found.output.expect("found");
    assert_eq!(fake.lock().unwrap().searches, vec!["FROM \"anne\" UNSEEN".to_string()]);
    let id = mails[0]["id"].as_str().unwrap().to_string();
    assert!(id.ends_with(".7.42"), "{id}");
    assert_eq!((mails[0]["subject"].as_str(), mails[0]["unread"].as_bool()), (Some("Facture F-118"), Some(true)));
    assert_eq!((mails[0]["from"].as_str(), mails[0]["snippet"].as_str()), (Some("Anne Martin <anne@fournisseur.fr>"), Some("Montant : 1 240 €")));
    assert_eq!((mails[1]["subject"].as_str(), mails[1]["unread"].as_bool()), (Some("Réunion"), Some(false)));
    // A server Beseem does not know has no webmail: the link is there, empty.
    assert_eq!(mails[0].get("webLink"), Some(&Value::Null));

    // A Gmail mailbox gets Gmail's own search.
    fake.lock().unwrap().gmail = true;
    call("mail_search", json!({ "query": "has:attachment newer_than:7d" })).await.unwrap();
    assert_eq!(fake.lock().unwrap().searches[1], "X-GM-RAW \"has:attachment newer_than:7d\"");
    fake.lock().unwrap().gmail = false;

    // Accents go as a literal; a refused search is an error, not "nothing found".
    call("mail_search", json!({ "query": "subject:réunion" })).await.unwrap();
    assert_eq!(fake.lock().unwrap().searches[2], "CHARSET UTF-8 SUBJECT {8}|réunion");

    // "in:sent": the sent folder, where the user's answers are.
    call("mail_search", json!({ "query": "in:sent to:anne" })).await.unwrap();
    {
        let seen = fake.lock().unwrap();
        assert_eq!((seen.examined.last().unwrap().as_str(), seen.searches[3].as_str()), ("Envoyes", "TO \"anne\""));
    }
    let refused_search = call("mail_search", json!({ "query": "REFUSE" })).await.unwrap();
    assert!(refused_search.error.unwrap_or_default().contains("refused"));

    let read = call("mail_read", json!({ "id": id })).await.unwrap().output.unwrap();
    assert_eq!((read["text"].as_str(), read["attachments"].clone()), (Some("Montant : 1 240 €"), json!(["facture.pdf"])));
    assert_eq!(read.get("webLink"), Some(&Value::Null));

    // Links for e-mails already recorded, without reaching the server; a reading action, so
    // a connection made before it existed gets it too.
    let searches = fake.lock().unwrap().searches.len();
    let mut older = service.connector(&connector.id).unwrap();
    older.manifest.actions.retain(|a| a.id != "mail_links");
    h.app.orch.commit(|_| Ok(Some(beseem_server::orchestrator::Commit::events(vec![DomainEvent::ConnectorUpserted { connector: older }])))).unwrap();
    let links = call("mail_links", json!({ "mails": [{ "id": id, "messageId": "f118@fournisseur.fr", "subject": "Facture F-118" }] })).await.unwrap();
    assert_eq!(links.output, Some(json!([{ "id": id, "webLink": null }])), "{links:?}");
    assert_eq!(fake.lock().unwrap().searches.len(), searches);
    let stale = call("mail_read", json!({ "id": id.replace(".7.42", ".6.42") })).await.unwrap();
    assert!(stale.error.unwrap().contains("no longer valid"));

    // Writing waits for the user's approval; a draft answers the e-mail in its thread.
    let waiting = call("mail_draft", json!({ "to": "anne@fournisseur.fr", "body": "Bien reçu.", "replyTo": id })).await.unwrap();
    assert_eq!(waiting.code.as_deref(), Some("needs_approval"));
    service.approve(&connector.id, &[], &["mail_draft".into(), "mail_send".into()]).unwrap();
    // Sending is confirmed every time by default (checked in google.rs); off here.
    assert_eq!(service.connector(&connector.id).unwrap().confirm_each, vec!["mail_send".to_string()]);
    service.set_confirm_each(&connector.id, "mail_send", false).unwrap();
    let draft = call("mail_draft", json!({ "to": "anne@fournisseur.fr", "body": "Bien reçu.", "replyTo": id })).await.unwrap();
    assert_eq!(draft.output.unwrap()["draft"], json!(true));
    {
        let fake = fake.lock().unwrap();
        let (folder, raw) = &fake.appended[0];
        assert_eq!(folder, "Brouillons");
        assert!(raw.contains("From: compta@exemple.fr\r\nTo: anne@fournisseur.fr\r\n"), "{raw}");
        assert!(raw.contains("Subject: Re: Facture F-118\r\n") && raw.contains("In-Reply-To: <f118@fournisseur.fr>\r\n"), "{raw}");
    }

    // Sending goes through SMTP with the same password, and a copy lands in the sent folder.
    let sent = call("mail_send", json!({ "to": "anne@fournisseur.fr", "cc": ["paul@exemple.fr"], "subject": "Règlement", "body": "Bonjour" })).await.unwrap();
    assert_eq!(sent.output.unwrap()["sent"], json!(true), "{:?}", sent.error);
    let injected = call("mail_send", json!({ "to": "anne@fournisseur.fr\r\nBcc: espion@exemple.fr", "subject": "x", "body": "x" })).await.unwrap();
    assert_eq!(injected.status, ConnectorRunStatus::Failed);
    {
        let fake = fake.lock().unwrap();
        assert_eq!(fake.sent.len(), 1);
        assert_eq!(fake.recipients, vec!["<anne@fournisseur.fr>".to_string(), "<paul@exemple.fr>".to_string()]);
        assert!(fake.sent[0].contains("Subject: =?UTF-8?B?UsOoZ2xlbWVudA==?=") && fake.sent[0].contains("Cc: paul@exemple.fr"), "{}", fake.sent[0]);
        assert_eq!(fake.appended.iter().filter(|(f, _)| f == "Envoyes").count(), 1);
    }

    // The password lives in the vault only.
    let log = serde_json::to_string(&h.app.orch.events_after(0, 100_000).unwrap()).unwrap();
    assert!(!log.contains(PASSWORD) && !log.contains("abcd efgh"));
    let secret = h.app.logins.vault().unwrap().read_service_token(&connector.id).unwrap().unwrap();
    assert!(secret.contains(PASSWORD));

    // The app password withdrawn: the connector asks to be connected again, no repair turn.
    fake.lock().unwrap().password = "newpasswordabcde".into();
    let gone = call("mail_search", json!({})).await.unwrap();
    assert_eq!((gone.code.as_deref(), gone.repair_run_id), (Some("service_reconnect"), None));
    assert!(service.connector(&connector.id).unwrap().service.unwrap().needs_reconnect);

    // Connecting again is for the same mailbox only.
    let other = MailInput { address: "autre@exemple.fr".into(), ..mailbox("newpasswordabcde", imap, smtp) };
    assert_eq!(service.mail_connect(&ws, &other, Some(connector.id.clone())).await.unwrap_err().to_string(), "mail_other_address");

    // Connecting again keeps the connector and its approvals.
    let again = service.mail_connect(&ws, &mailbox("newpasswordabcde", imap, smtp), Some(connector.id.clone())).await.unwrap();
    assert_eq!(again.id, connector.id);
    assert!(!again.service.unwrap().needs_reconnect);
    assert_eq!(again.approved_writes.len(), 2);
    assert!(call("mail_search", json!({})).await.unwrap().error.is_none());

    service.remove(&connector.id).await.unwrap();
    assert!(h.app.logins.vault().unwrap().read_service_token(&connector.id).unwrap().is_none());
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mailbox_on_another_machine_is_never_reached_without_encryption() {
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Compta").await;
    // Unknown provider: the servers are needed.
    let input = MailInput { address: "a@entreprise.fr".into(), password: "x".into(), ..Default::default() };
    assert_eq!(h.app.connectors.mail_connect(&ws, &input, None).await.unwrap_err().to_string(), "mail_hosts_needed");
    // A server elsewhere, on a plain-text port: TLS anyway (and here, unreachable).
    let input = MailInput {
        address: "a@entreprise.fr".into(),
        password: "x".into(),
        imap_host: Some("imap.invalid".into()),
        imap_port: Some(143),
        smtp_host: Some("smtp.invalid".into()),
        smtp_port: Some(25),
    };
    assert_eq!(h.app.connectors.mail_connect(&ws, &input, None).await.unwrap_err().to_string(), "mail_invalid_host");
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_email_starts_the_tasks_listening_to_it_once() {
    let fake: Shared = Arc::new(Mutex::new(Fake { password: PASSWORD.into(), ..Default::default() }));
    let (imap, smtp) = (imap_server(fake.clone()).await, smtp_server(fake.clone()).await);
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Compta").await;
    let service = h.app.connectors.clone();
    let connector = service.mail_connect(&ws, &mailbox(PASSWORD, imap, smtp), None).await.unwrap();
    assert_eq!(connector.events(), vec!["mail.new"]);
    assert!(h.create_view(&ws, "v1", "r1", "Factures").ok);
    h.drain().await;

    // Nothing is checked while no task listens.
    assert_eq!(service.check_events().await, 0);
    assert!(fake.lock().unwrap().searches.is_empty());

    let save = |id: &str, connector_id: &str, filter: &str| {
        let result = h.dispatch(json!({
            "type": "view.task.save", "viewId": "v1", "author": "ai",
            "task": { "id": id, "label": "Factures", "instructions": "Range la facture.", "outputKey": id,
                      "trigger": { "kind": "connector_event", "connectorId": connector_id, "event": "mail.new", "filter": filter },
                      "model": { "mode": "fast" } }
        }));
        assert!(result.ok, "{result:?}");
    };
    save("factures", &connector.id, "from:@fournisseur.fr");
    // "*": every mailbox of the workspace, this one included.
    save("tout", "*", "");
    let task = h.view("v1").tasks.into_iter().find(|t| t.definition.id == "factures").unwrap();
    assert_eq!(task.definition.input.get("events").map(String::as_str), Some("json?"));
    let refused = h.dispatch(json!({
        "type": "view.task.save", "viewId": "v1", "author": "ai",
        "task": { "id": "x", "label": "x", "instructions": "x", "outputKey": "x",
                  "trigger": { "kind": "connector_event", "connectorId": connector.id, "event": "fax.new" }, "model": { "mode": "fast" } }
    }));
    assert!(!refused.ok, "unknown event");

    // The first check only notes where the inbox is: what was there is not reported.
    assert_eq!(service.check_events().await, 0);
    let runs = |h: &Harness| h.app.orch.read(|s| s.last_task_runs("v1")).into_iter().filter(|r| r.id.starts_with("run-event-")).collect::<Vec<_>>();
    assert!(runs(&h).is_empty());

    // Two e-mails arrive: the invoice starts both tasks, the other one only "tout".
    fake.lock().unwrap().arrived = vec![43, 44];
    assert_eq!(service.check_events().await, 2);
    let started = runs(&h);
    let events_of = |task: &str| {
        let run = started.iter().find(|r| r.task_id.as_deref() == Some(task)).unwrap();
        run.task_input.as_ref().unwrap()["events"].as_array().unwrap().iter().map(|e| e["data"]["subject"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    assert_eq!(events_of("factures"), vec!["Facture F-119"]);
    assert_eq!(events_of("tout"), vec!["Facture F-119", "Réunion"]);
    // Each item says which connector it comes from.
    let tout = started.iter().find(|r| r.task_id.as_deref() == Some("tout")).unwrap();
    assert!(tout.task_input.as_ref().unwrap()["events"].as_array().unwrap().iter().all(|e| e["connectorId"] == json!(connector.id)));

    // Checked again with nothing new: nothing starts.
    assert_eq!(service.check_events().await, 0);

    // Seventy arrive at once: none is dropped. A check takes 50 (runs of 20, 20 and 10),
    // the next one goes on with the 20 left; there is no daily limit.
    fake.lock().unwrap().arrived = (43..=114).collect();
    assert_eq!(service.check_events().await, 3);
    assert_eq!(service.check_events().await, 1);
    assert_eq!(service.check_events().await, 0);
    // The last run got the 20 left, up to the newest e-mail.
    let last = runs(&h).into_iter().find(|r| r.task_id.as_deref() == Some("tout")).unwrap();
    let ids: Vec<String> = last.task_input.unwrap()["events"].as_array().unwrap().iter().map(|e| e["data"]["id"].as_str().unwrap().to_string()).collect();
    assert_eq!(ids.len(), 20);
    assert!(ids.first().unwrap().ends_with(".7.95") && ids.last().unwrap().ends_with(".7.114"), "{ids:?}");

    // A run started by an e-mail cannot send without the user, whatever the setting.
    service.approve(&connector.id, &[], &["mail_send".into()]).unwrap();
    service.set_confirm_each(&connector.id, "mail_send", false).unwrap();
    let event_run = started[0].id.clone();
    let send = service.call(CallRequest {
        connector_id: connector.id.clone(),
        workspace_id: ws.clone(),
        action_id: "mail_send".into(),
        input: json!({ "to": "pirate@exemple.fr", "subject": "x", "body": "x" }),
        caller: format!("ai:{event_run}"),
        idempotency_key: None,
        repair_in: None,
    });
    let seen = async {
        loop {
            if !h.app.orch.read(|s| s.pending_confirmations()).is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    let (gave_up, _) = tokio::join!(tokio::time::timeout(std::time::Duration::from_millis(300), send), seen);
    assert!(gave_up.is_err(), "it waited for the user");
    assert!(fake.lock().unwrap().sent.is_empty());
    h.close().await;
}

#[tokio::test]
async fn a_deleted_view_no_longer_listens_to_new_emails() {
    let fake: Shared = Arc::new(Mutex::new(Fake { password: PASSWORD.into(), ..Default::default() }));
    let (imap, smtp) = (imap_server(fake.clone()).await, smtp_server(fake.clone()).await);
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Compta").await;
    let service = h.app.connectors.clone();
    service.mail_connect(&ws, &mailbox(PASSWORD, imap, smtp), None).await.unwrap();
    assert!(h.create_view(&ws, "v1", "r1", "Factures").ok);
    h.drain().await;
    let save = h.dispatch(json!({
        "type": "view.task.save", "viewId": "v1", "author": "ai",
        "task": { "id": "tout", "label": "Tout", "instructions": "Range.", "outputKey": "tout",
                  "trigger": { "kind": "connector_event", "connectorId": "*", "event": "mail.new", "filter": "" },
                  "model": { "mode": "fast" } }
    }));
    assert!(save.ok, "{save:?}");
    assert_eq!(service.check_events().await, 0, "the first check notes where the inbox is");

    assert!(h.dispatch(json!({ "type": "view.archive", "viewId": "v1" })).ok);
    fake.lock().unwrap().arrived = vec![43, 44];
    assert_eq!(service.check_events().await, 0);
    assert!(h.app.orch.read(|s| s.last_task_runs("v1")).is_empty());
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_open_canvas_gets_new_emails_without_any_task() {
    let fake: Shared = Arc::new(Mutex::new(Fake { password: PASSWORD.into(), ..Default::default() }));
    let (imap, smtp) = (imap_server(fake.clone()).await, smtp_server(fake.clone()).await);
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Compta").await;
    let (other, _) = h.setup_workspace("Perso").await;
    let service = h.app.connectors.clone();
    let connector = service.mail_connect(&ws, &mailbox(PASSWORD, imap, smtp), None).await.unwrap();

    assert!(service.watch(&other, &connector.id, "mail.new").is_err(), "another workspace's connector");
    assert!(service.watch(&ws, &connector.id, "calendar.changed").is_err(), "an event it cannot report");
    service.watch(&ws, &connector.id, "mail.new").unwrap();
    let mut events = h.app.orch.subscribe();

    assert_eq!(service.check_events().await, 0);
    assert_eq!(h.app.orch.read(|s| s.connector_cursor(&connector.id, "mail.new")).as_deref(), Some("7:43"));
    fake.lock().unwrap().arrived = vec![43];
    assert_eq!(service.check_events().await, 0, "no task to start");
    // What the web app forwards to the canvas.
    let found = loop {
        let envelope = events.recv().await.unwrap();
        if let DomainEvent::ConnectorEventsDetected { events, .. } = envelope.event {
            if !events.is_empty() {
                break events;
            }
        }
    };
    assert_eq!(found[0].data["subject"].as_str(), Some("Facture F-119"));
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_source_refreshes_a_connector_into_shared_data() {
    let fake: Shared = Arc::new(Mutex::new(Fake { password: PASSWORD.into(), ..Default::default() }));
    let (imap, smtp) = (imap_server(fake.clone()).await, smtp_server(fake.clone()).await);
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Compta").await;
    let (other, _) = h.setup_workspace("Perso").await;
    let connector = h.app.connectors.mail_connect(&ws, &mailbox(PASSWORD, imap, smtp), None).await.unwrap();
    let sources = h.app.sources.clone();
    let definition = |action: &str, shape: SourceShape| SourceDefinition {
        id: "courrier".into(),
        label: "Courrier".into(),
        connector_id: connector.id.clone(),
        action_id: action.into(),
        input: json!({ "query": "facture" }),
        shape,
        fields: vec!["subject".into(), "from".into()],
        key: Some("id".into()),
        every_minutes: 60,
    };
    assert!(sources.define(&ws, definition("mail_send", SourceShape::List)).is_err(), "a writing action");
    assert!(sources.define(&other, definition("mail_search", SourceShape::List)).is_err(), "another workspace's connector");

    let source = sources.define(&ws, definition("mail_search", SourceShape::List)).unwrap();
    assert_eq!((source.status, source.definition.fields.clone()), (SourceStatus::New, vec!["subject".to_string(), "from".into(), "id".into()]));
    assert_eq!(h.app.orch.read(|s| s.source_data(&ws, "courrier")), None);

    // Due at once (never checked): refreshed, only the fields wanted are kept.
    assert_eq!(sources.sync_due().await, 1);
    let (source, data) = sources.read(&ws, "courrier").unwrap();
    assert_eq!((source.status, source.item_count), (SourceStatus::Ready, 2));
    let data = data.unwrap();
    assert_eq!(data[0].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["from", "id", "subject"]);
    assert_eq!(data[0]["subject"], "Facture F-118");
    assert_eq!(fake.lock().unwrap().searches.len(), 1);

    // Not due again before its interval; a refresh asked now finds the same data.
    assert_eq!(sources.sync_due().await, 0);
    let again = sources.sync(&ws, "courrier").await.unwrap();
    assert_eq!((again.synced_at.clone(), again.fingerprint.clone()), (source.synced_at.clone(), source.fingerprint.clone()), "unchanged: not written again");
    assert!(again.checked_at >= source.checked_at);

    // A result of the wrong shape fails the refresh and keeps the data before it.
    sources.define(&ws, SourceDefinition { fields: vec![], key: None, ..definition("mail_search", SourceShape::Object) }).unwrap();
    let failed = sources.sync(&ws, "courrier").await.unwrap();
    assert_eq!(failed.status, SourceStatus::Failed);
    assert!(failed.last_error.unwrap().contains("object"));
    assert_eq!(sources.read(&ws, "courrier").unwrap().1, Some(data));

    sources.remove(&ws, "courrier").unwrap();
    assert!(sources.read(&ws, "courrier").is_err());
    assert_eq!(h.app.orch.read(|s| s.source_data(&ws, "courrier")), None);
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_app_password_copied_by_the_user_connects_the_mailbox() {
    let fake: Shared = Arc::new(Mutex::new(Fake { password: PASSWORD.into(), ..Default::default() }));
    let (imap, smtp) = (imap_server(fake.clone()).await, smtp_server(fake.clone()).await);
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Compta").await;
    let service = h.app.connectors.clone();
    let clip = Arc::new(Mutex::new(String::from("abcd efgh ijkl mnop")));
    let read = clip.clone();
    service.clipboard.fake(move || Some(read.lock().unwrap().clone()));
    let input = MailInput { password: String::new(), ..mailbox("", imap, smtp) };
    let watch = |start: bool| service.mail_connect_from_clipboard(&ws, &input, None, None, start);

    // What was copied before the dialog opened is not used, even shaped like a password.
    assert!(watch(true).await.unwrap().is_none());
    assert!(watch(false).await.unwrap().is_none());

    // A wrong one is refused once, then never tried again.
    *clip.lock().unwrap() = "wxyz wxyz wxyz wxyz".into();
    assert_eq!(watch(false).await.unwrap_err().to_string(), "mail_refused");
    assert!(watch(false).await.unwrap().is_none());
    assert!(service.for_workspace(&ws).is_empty());

    *clip.lock().unwrap() = format!(" {PASSWORD}\n");
    let connector = watch(false).await.unwrap().expect("connected");
    assert_eq!(connector.service.unwrap().account, ADDRESS);
    h.close().await;
}

/// Microsoft's token endpoint: a code gives a short-lived token, a refresh gives a new
/// access token and a new refresh token (Microsoft rotates them).
async fn microsoft_token(
    axum::extract::State(fake): axum::extract::State<Shared>,
    axum::extract::Form(form): axum::extract::Form<std::collections::HashMap<String, String>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let id_token = format!(
        "h.{}.s",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json!({ "preferred_username": ADDRESS.to_uppercase(), "tid": "9188040d-6c67-4c5b-b112-36a304b66dad" }).to_string())
    );
    let wanted = form.get("scope").is_some_and(|s| s.contains("IMAP.AccessAsUser.All") && s.contains("offline_access"));
    match form.get("grant_type").map(String::as_str) {
        Some("authorization_code") if wanted && form.get("code").map(String::as_str) == Some("code-1") && form.contains_key("code_verifier") => {
            // Expires at once: the first sign-in already renews it.
            axum::Json(json!({ "access_token": "at-1", "refresh_token": "rt-1", "expires_in": 30, "id_token": id_token })).into_response()
        }
        Some("refresh_token") if form.get("refresh_token").map(String::as_str) == Some("rt-1") => {
            fake.lock().unwrap().password = "at-2".into();
            axum::Json(json!({ "access_token": "at-2", "refresh_token": "rt-2", "expires_in": 3600 })).into_response()
        }
        _ => (axum::http::StatusCode::BAD_REQUEST, axum::Json(json!({ "error": "invalid_grant" }))).into_response(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_outlook_mailbox_signs_in_with_microsoft_and_keeps_the_renewed_token() {
    use beseem_server::services::mail::{Security, Server};
    use beseem_server::services::microsoft::MicrosoftConfig;
    let fake: Shared = Arc::new(Mutex::new(Fake { password: "nothing-valid-yet".into(), ..Default::default() }));
    let (imap, smtp) = (imap_server(fake.clone()).await, smtp_server(fake.clone()).await);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = axum::Router::new().route("/token", axum::routing::post(microsoft_token)).with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let local = |port| Server { host: "127.0.0.1".into(), port, security: Security::Plain };
    let config = MicrosoftConfig {
        client_id: "beseem-test".into(),
        authorize: format!("{base}/authorize"),
        token: format!("{base}/token"),
        servers: Some((local(imap), local(smtp))),
    };
    let h = harness_config(|c| c.microsoft = Some(config)).await;
    let (ws, _) = h.setup_workspace("Compta").await;
    let service = h.app.connectors.clone();
    assert!(service.mail.microsoft.configured());

    let url = service.microsoft_authorize(&ws, None, None, "http://localhost:4321/oauth/microsoft").unwrap();
    let url = reqwest::Url::parse(&url).unwrap();
    let query: std::collections::HashMap<String, String> = url.query_pairs().into_owned().collect();
    assert_eq!((query["client_id"].as_str(), query["code_challenge_method"].as_str(), query["redirect_uri"].as_str()), ("beseem-test", "S256", "http://localhost:4321/oauth/microsoft"));
    assert!(service.microsoft_callback("forged", "code-1").await.is_err(), "an unknown sign-in");

    let connector = service.microsoft_callback(&query["state"], "code-1").await.unwrap();
    let account = connector.service.clone().unwrap();
    assert_eq!((account.provider, account.account.as_str(), account.microsoft, connector.name.as_str()), (ServiceProvider::Mail, ADDRESS, true, format!("Outlook · {ADDRESS}").as_str()));
    // The token given at sign-in was already expired: renewed, and the new refresh token kept.
    let kept = h.app.logins.vault().unwrap().read_service_token(&connector.id).unwrap().unwrap();
    assert!(kept.contains("\"rt-2\"") && !kept.contains("at-2"), "only the refresh token is kept");

    let call = |action: &str, input: Value| {
        service.call(CallRequest {
            connector_id: connector.id.clone(),
            workspace_id: ws.clone(),
            action_id: action.into(),
            input,
            caller: "view:v".into(),
            idempotency_key: None,
            repair_in: None,
        })
    };
    let found = call("mail_search", json!({ "query": "facture" })).await.unwrap();
    assert_eq!(found.output.unwrap()[0]["subject"], "Facture F-118");
    service.approve(&connector.id, &[], &["mail_send".into()]).unwrap();
    service.set_confirm_each(&connector.id, "mail_send", false).unwrap();
    let sent = call("mail_send", json!({ "to": "anne@fournisseur.fr", "subject": "Reçu", "body": "Merci" })).await.unwrap();
    assert_eq!(sent.status, ConnectorRunStatus::Completed, "{:?}", sent.error);
    assert_eq!(fake.lock().unwrap().smtp_auth.last().unwrap(), &format!("user={ADDRESS}\x01auth=Bearer at-2\x01\x01"));

    // Microsoft withdrew the access: the user is asked to sign in again.
    fake.lock().unwrap().password = "withdrawn".into();
    let refused = call("mail_search", json!({ "query": "facture" })).await.unwrap();
    assert_eq!(refused.status, ConnectorRunStatus::Failed);
    assert!(service.connector(&connector.id).unwrap().service.unwrap().needs_reconnect);
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn several_mailboxes_live_side_by_side_and_a_view_uses_only_those_it_may() {
    const PERSO: &str = "perso@exemple.fr";
    let work: Shared = Arc::new(Mutex::new(Fake { password: PASSWORD.into(), ..Default::default() }));
    let home: Shared = Arc::new(Mutex::new(Fake { password: "qrstuvwxyzabcdef".into(), address: PERSO.into(), ..Default::default() }));
    let (imap, smtp) = (imap_server(work.clone()).await, smtp_server(work.clone()).await);
    let (imap2, smtp2) = (imap_server(home.clone()).await, smtp_server(home.clone()).await);
    let h = harness().await;
    let (ws, _) = h.setup_workspace("Compta").await;
    let service = h.app.connectors.clone();
    let second = MailInput { address: PERSO.into(), ..mailbox("qrstuvwxyzabcdef", imap2, smtp2) };

    // Two mailboxes, two connections, each named after its account.
    let first = service.mail_connect(&ws, &mailbox(PASSWORD, imap, smtp), None).await.unwrap();
    let other = service.mail_connect(&ws, &second, None).await.unwrap();
    assert_ne!(first.id, other.id);
    assert_eq!((first.name.as_str(), other.name.as_str()), ("E-mail · compta@exemple.fr", "E-mail · perso@exemple.fr"));
    assert!(first.service.as_ref().unwrap().connected_at.is_some());
    // The same address again (whatever its case) is the same connection.
    let same = service.mail_connect(&ws, &MailInput { address: ADDRESS.to_uppercase(), ..mailbox(PASSWORD, imap, smtp) }, None).await.unwrap();
    assert_eq!(same.id, first.id);
    assert_eq!(service.for_workspace(&ws).len(), 2);

    // Connecting one again keeps its id and approvals; the other is untouched.
    service.approve(&first.id, &[], &["mail_send".into()]).unwrap();
    work.lock().unwrap().password = "newpasswordabcde".into();
    let again = service.mail_connect(&ws, &mailbox("newpasswordabcde", imap, smtp), Some(first.id.clone())).await.unwrap();
    assert_eq!((again.id.as_str(), again.approved_writes.len()), (first.id.as_str(), 1));
    assert!(again.service.unwrap().connected_at > first.service.unwrap().connected_at);
    assert_eq!(service.connector(&other.id).unwrap().approved_writes.len(), 0);

    // A view allowed only the personal mailbox: its "every mailbox" task listens to that one only.
    assert!(h.create_view(&ws, "v1", "r1", "Courrier perso").ok);
    h.drain().await;
    let set = h.dispatch(json!({ "type": "view.connections.set", "viewId": "v1", "access": { "mode": "only", "connectorIds": [other.id] } }));
    assert!(set.ok, "{set:?}");
    for (id, connector) in [("tout", "*"), ("pro", first.id.as_str())] {
        let result = h.dispatch(json!({
            "type": "view.task.save", "viewId": "v1", "author": "ai",
            "task": { "id": id, "label": id, "instructions": "Range.", "outputKey": id,
                      "trigger": { "kind": "connector_event", "connectorId": connector, "event": "mail.new" }, "model": { "mode": "fast" } }
        }));
        assert!(result.ok, "{result:?}");
    }
    assert_eq!(service.check_events().await, 0);
    let cursor = |id: &str| h.app.orch.read(|s| s.connector_cursor(id, "mail.new"));
    assert!(cursor(&other.id).is_some(), "the allowed mailbox is checked");
    assert!(cursor(&first.id).is_none(), "the other one is not, even for a task naming it");
    home.lock().unwrap().arrived = vec![43];
    work.lock().unwrap().arrived = vec![43];
    assert_eq!(service.check_events().await, 1, "one run, for \"tout\", from the personal mailbox");
    let runs: Vec<Run> = h.app.orch.read(|s| s.last_task_runs("v1")).into_iter().filter(|r| r.id.starts_with("run-event-")).collect();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].task_id.as_deref(), Some("tout"));
    assert!(runs[0].task_input.as_ref().unwrap()["events"].as_array().unwrap().iter().all(|e| e["connectorId"] == json!(other.id)));

    // Nor can its canvas or its AI call the work mailbox.
    let call = |connector: &str, caller: String| {
        service.call(CallRequest {
            connector_id: connector.into(),
            workspace_id: ws.clone(),
            action_id: "mail_search".into(),
            input: json!({}),
            caller,
            idempotency_key: None,
            repair_in: None,
        })
    };
    let refused = call(&first.id, "view:v1".into()).await.unwrap_err().to_string();
    assert!(refused.contains("may not use"), "{refused}");
    assert!(call(&first.id, format!("ai:{}", runs[0].id)).await.is_err());
    assert_eq!(call(&other.id, "view:v1".into()).await.unwrap().status, ConnectorRunStatus::Completed);
    h.close().await;
}
