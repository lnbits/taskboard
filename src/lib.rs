use lnbits::extension::host as h;
use serde_json::{Value as V, json};
wit_bindgen::generate!({path:"wasm/taskboard.wit",world:"taskboard", generate_all});
type Res<T = V> = Result<T, &'static str>;
const APP: &str = "taskboard";
const E: &str = "entries";
const O: &str = "orders";
fn id() -> String {
    h::random_id(&h::RandomIdRequest { prefix: "r".into() }).id
}
fn now() -> u64 {
    h::now().timestamp
}
fn text<'a>(v: &'a V, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("").trim()
}
fn field<'a>(v: &'a V, k: &str) -> Res<&'a str> {
    let t = text(v, k);
    if t.is_empty() || t.len() > 2000 {
        return Err("Missing or invalid field");
    }
    Ok(t)
}
fn num(v: &V, k: &str) -> u64 {
    v[k].as_u64()
        .or_else(|| text(v, k).parse().ok())
        .unwrap_or_default()
}
fn bounded(v: &V, k: &str, max: u64) -> Res<u64> {
    let n = num(v, k);
    if n == 0 || n > max {
        Err("Amount out of range")
    } else {
        Ok(n)
    }
}
fn tx<T>(f: impl FnOnce(&str) -> Res<T>) -> Res<T> {
    let t = h::storage_start_transaction();
    match f(&t.tx_id) {
        Ok(x) if h::storage_commit_transaction(&t).ok => Ok(x),
        Ok(_) => Err("Commit uncertain"),
        Err(e) => {
            h::storage_rollback_transaction(&t);
            Err(e)
        }
    }
}
fn decode(row: &V) -> Res {
    serde_json::from_str(text(row, "data_json")).map_err(|_| "Invalid record")
}
fn get(table: &str, key: &str, t: Option<&str>) -> Res {
    if key.is_empty() || key.len() > 128 {
        return Err("Invalid ID");
    }
    let r = h::storage_get(&h::StorageGetRequest {
        table: table.into(),
        id: key.into(),
        tx_id: t.map(Into::into),
    });
    decode(&serde_json::from_str(&r.data_json.ok_or("Not found")?).map_err(|_| "Invalid row")?)
}
fn put(table: &str, v: &V, t: Option<&str>) -> Res<()> {
    let mut row = json!({"id":field(v,"id")?,"wallet":text(v,"wallet"),"parent":text(v,"parent"),"data_json":v.to_string()});
    let fields: &[_] = match table {
        E => &["title", "description", "updated"],
        O => &[
            "task", "assignee", "stage", "notes", "reward", "updated", "status",
        ],
        _ => &["hash"],
    };
    for key in fields {
        row[*key] = v[*key].clone();
    }
    if !h::storage_set(&h::StorageSetRequest {
        table: table.into(),
        data_json: row.to_string(),
        tx_id: t.map(Into::into),
    })
    .ok
    {
        return Err("Storage failed");
    }
    Ok(())
}
fn change(table: &str, key: &str, f: impl FnOnce(&mut V) -> Res<()>) -> Res {
    tx(|t| {
        let mut v = get(table, key, Some(t))?;
        f(&mut v)?;
        put(table, &v, Some(t))?;
        Ok(v)
    })
}

fn remove(table: &str, key: &str, t: &str) -> Res<()> {
    if !h::storage_delete(&h::StorageDeleteRequest {
        table: table.into(),
        id: key.into(),
        tx_id: Some(t.into()),
    })
    .ok
    {
        return Err("Delete failed");
    }
    Ok(())
}
fn rows(table: &str, filter: V, options: &V, t: Option<&str>, limit: u32) -> Res<(Vec<V>, u64)> {
    let (sort_fields, search_fields): (&[_], &[_]) = match table {
        E => (
            &["title", "description", "updated", "id"],
            &["title", "description"],
        ),
        O => (
            &[
                "task", "stage", "notes", "assignee", "reward", "status", "updated", "id",
            ],
            &["task", "stage", "assignee", "notes", "status"],
        ),
        _ => (&["id"], &[]),
    };
    let requested = text(options, "sort");
    let sort = if sort_fields.contains(&requested) {
        requested
    } else {
        "id"
    };
    let r = h::storage_get_paginated(&h::StoragePaginatedRequest {
        table: table.into(),
        filters_json: filter.to_string(),
        search: text(options, "search").chars().take(100).collect(),
        search_fields: search_fields.iter().map(|x| x.to_string()).collect(),
        sort_by: sort.into(),
        descending: text(options, "desc") == "true",
        limit,
        offset: num(options, "offset").min(1_000_000) as u32,
        tx_id: t.map(Into::into),
    });
    let page: Vec<V> = serde_json::from_str(&r.rows_json).map_err(|_| "Invalid list")?;
    Ok((page.iter().map(decode).collect::<Res<_>>()?, r.total))
}
fn wallet_list() -> Vec<V> {
    h::list_user_wallets(&h::WalletsRequest {
        wallet_type: Some("lightning".into()),
    })
    .wallets
    .into_iter()
    .map(|w| json!({"id":w.id,"name":w.name,"type":w.wallet_type,"ready":w.receiving_ready}))
    .collect()
}

fn dashboard(v: V) -> Res {
    let empty = V::Null;
    let (boards, count) = rows(
        E,
        json!({}),
        if text(&v, "list") == "boards" {
            &v
        } else {
            &empty
        },
        None,
        25,
    )?;
    let filter = if text(&v, "board").is_empty() {
        json!({})
    } else {
        json!({"parent":field(&v,"board")?})
    };
    let (tasks, total) = rows(
        O,
        filter,
        if text(&v, "list") == "boards" {
            &empty
        } else {
            &v
        },
        None,
        25,
    )?;
    Ok(
        json!({"entries":boards,"orders":tasks,"boardsTotal":count,"tasksTotal":total,"wallets":wallet_list()}),
    )
}
fn manage(v: V) -> Res {
    match text(&v, "action") {
        "create" | "edit" => {
            let wallet = field(&v, "wallet")?;
            if !wallet_list().iter().any(|w| w["id"] == wallet) {
                return Err("Select an owned Lightning wallet");
            }
            let mut board = if v["action"] == "create" {
                json!({"id":id(),"active":true,"created":now()})
            } else {
                get(E, field(&v, "id")?, None)?
            };
            if board["deleting"] == true {
                return Err("Finish removing the board");
            }
            if field(&v, "title")?.len() > 128 || text(&v, "description").len() > 512 {
                return Err("Shorten the board name or description");
            }
            board["wallet"] = json!(wallet);
            board["title"] = json!(text(&v, "title"));
            board["description"] = json!(text(&v, "description"));
            board["updated"] = json!(now());
            for k in ["publicTasks", "publicAssign", "publicDelete", "publicEdit"] {
                board[k] = json!(v[k] == true)
            }
            put(E, &board, None)?;
            Ok(board)
        }
        "toggle" => change(E, field(&v, "id")?, |e| {
            if e["deleting"] == true {
                return Err("Finish removing the board");
            }
            e["active"] = json!(e["active"] != true);
            e["updated"] = json!(now());
            Ok(())
        }),
        "remove" => remove_board(field(&v, "id")?),
        _ => apply(v, true),
    }
}
// Delete in bounded batches. Marking the board inactive prevents guest writes between calls.
fn remove_board(key: &str) -> Res {
    tx(|t| {
        let mut board = get(E, key, Some(t))?;
        let (_, locked) = rows(
            O,
            json!({"parent":key,"status":"uncertain"}),
            &V::Null,
            Some(t),
            0,
        )?;
        if locked > 0 {
            return Err("Resolve pending rewards before deleting this board");
        }
        let (tasks, total) = rows(O, json!({"parent":key}), &V::Null, Some(t), 20)?;
        for task in &tasks {
            remove(O, field(task, "id")?, t)?
        }
        if total > tasks.len() as u64 {
            board["deleting"] = json!(true);
            board["active"] = json!(false);
            put(E, &board, Some(t))?;
        } else {
            remove(E, key, t)?
        }
        Ok(json!({"remaining":total-tasks.len() as u64}))
    })
}
fn active(key: &str) -> Res {
    let e = get(E, key, None)?;
    if e["active"] != true {
        return Err("Disabled");
    }
    Ok(e)
}

fn public(e: &V) -> V {
    let mut out = json!({});
    for k in [
        "title",
        "description",
        "publicTasks",
        "publicAssign",
        "publicDelete",
        "publicEdit",
    ] {
        if !e[k].is_null() {
            out[k] = e[k].clone()
        }
    }
    out
}
struct Port;
fn run(raw: String, f: fn(V) -> Res, lnurl: bool) -> String {
    let result = serde_json::from_str(&raw)
        .map_err(|_| "Invalid JSON")
        .and_then(f);
    let (status, body) = match result {
        Ok(x) => (200, x),
        Err(reason) if lnurl => (200, json!({"status":"ERROR","reason":reason})),
        Err(reason) => (400, json!({"detail":reason})),
    };
    json!({"status":status,"headers":{"cache-control":"private, no-store"},"body":body}).to_string()
}
impl Guest for Port {
    fn manifest(raw: String) -> String {
        let board = serde_json::from_str::<V>(&raw)
            .ok()
            .and_then(|v| active(text(&v, "id")).ok());
        match board {
            Some(e)=>json!({"name":e["title"],"short_name":text(&e,"title").chars().take(64).collect::<String>(),
                "description":e["description"],"theme_color":"#1F2234","background_color":"#1F2234",
                "icons":[{"src":"/ext-assets/taskboard/assets/icon.png","sizes":"128x128"}],
                "shortcuts":[{"name":e["title"]}]}).to_string(),
            None=>"{}".into()
        }
    }
    fn manage(s: String) -> String {
        run(s, manage, false)
    }
    fn dashboard(s: String) -> String {
        run(s, dashboard, false)
    }
    fn show(s: String) -> String {
        run(s, show, false)
    }
    fn submit(s: String) -> String {
        run(s, submit, false)
    }
}
export!(Port);
#[test]
fn public_data_omits_keys() {
    let row = json!({"title":"shop","secret":"redact","k1":"redact","wallet":"redact","access":"redact","privateKey":"redact"});
    assert_eq!(public(&row), json!({"title":"shop"}));
}
#[test]
fn rejects_bad_amounts() {
    for x in [
        json!({"n":-1}),
        json!({"n":0}),
        json!({"n":"NaN"}),
        json!({"n":101}),
    ] {
        assert!(bounded(&x, "n", 100).is_err())
    }
    assert_eq!(bounded(&json!({"n":"100"}), "n", 100), Ok(100));
}

fn task_view(task: &V) -> V {
    let mut out = json!({});
    for k in [
        "id", "task", "assignee", "notes", "stage", "reward", "status", "version", "updated",
    ] {
        out[k] = task[k].clone()
    }
    out
}
fn show(v: V) -> Res {
    let e = active(field(&v, "id")?)?;
    let mut board = public(&e);
    let (tasks, total) = rows(O, json!({"parent":e["id"]}), &v, None, 100)?;
    board["tasks"] = json!(tasks.iter().map(task_view).collect::<Vec<_>>());
    board["tasksTotal"] = json!(total);
    Ok(board)
}
fn submit(v: V) -> Res {
    apply(v, false)
}
fn allowed(e: &V, action: &str, owner: bool) -> bool {
    owner
        || match action {
            "add" => e["publicTasks"] == true,
            "move" => e["publicEdit"] == true || e["publicAssign"] == true,
            "delete" => e["publicDelete"] == true,
            _ => false,
        }
}
fn update_fields(task: &mut V, v: &V, board: &V, owner: bool, adding: bool) -> Res<()> {
    if !owner
        && !adding
        && board["publicEdit"] != true
        && ["notes", "stage"]
            .iter()
            .any(|k| !v[*k].is_null() && text(v, k) != text(task, k))
    {
        return Err("Editing stages and notes is disabled");
    }
    if owner || adding {
        task["task"] = json!(field(v, "task")?);
    }
    if owner {
        task["reward"] = if v["reward"].is_null() {
            task["reward"].clone()
        } else if v["reward"] == 0 || v["reward"] == "0" {
            json!(0)
        } else {
            json!(bounded(v, "reward", 100_000_000)?)
        };
    }
    if text(v, "notes").len() > 2000 || text(v, "assignee").len() > 2000 {
        return Err("Shorten the notes or assignee");
    }
    if !v["assignee"].is_null() {
        if !owner && board["publicAssign"] != true && text(v, "assignee") != text(task, "assignee")
        {
            return Err("Assignment disabled");
        }
        task["assignee"] = json!(text(v, "assignee"));
    }
    if !v["stage"].is_null() {
        if !matches!(text(v, "stage"), "todo" | "doing" | "done") {
            return Err("Unknown stage");
        }
        if adding && !owner && text(v, "stage") != "todo" {
            return Err("New tasks must start in To do");
        }
        task["stage"] = json!(text(v, "stage"));
    }
    if !v["notes"].is_null() {
        task["notes"] = json!(text(v, "notes"))
    }
    Ok(())
}
fn apply(v: V, owner: bool) -> Res {
    let board = active(field(&v, "id")?)?;
    let action = field(&v, "action")?;
    if !allowed(&board, action, owner) {
        return Err("Action disabled on this board");
    }
    if action == "add" {
        let mut task = json!({"id":id(),"parent":board["id"],"notes":"","stage":"todo","status":"open","assignee":"","reward":0,"created":now(),"updated":now(),"version":1});
        update_fields(&mut task, &v, &board, owner, true)?;
        put(O, &task, None)?;
        return Ok(task_view(&task));
    }
    let key = field(&v, "taskId")?;
    let task = get(O, key, None)?;
    if task["parent"] != board["id"] || num(&v, "version") != num(&task, "version") {
        return Err("Task changed. Refresh and check it again");
    }
    if action == "reconcile" && owner && task["status"] == "uncertain" {
        return reconcile(&task, &v);
    }
    if action == "pay" && owner {
        return pay(&board, &task, &v);
    }
    if task["status"] == "uncertain" {
        return Err("Check the outstanding payment first");
    }
    if action == "delete" && (owner || task["status"] == "open") {
        tx(|t| remove(O, key, t))?;
        return Ok(json!({"deleted":true}));
    }
    if task["status"] != "open" && !(owner && task["status"] == "failed") {
        return Err("Task is locked");
    }
    let row = change(O, key, |o| {
        match action {
            "move" => update_fields(o, &v, &board, owner, false)?,
            "complete" if owner && o["stage"] == "done" && num(o, "reward") == 0 => {
                o["status"] = json!("complete")
            }
            _ => return Err("Invalid operation"),
        }
        advance(o);
        Ok(())
    })?;
    Ok(task_view(&row))
}
fn advance(task: &mut V) {
    task["updated"] = json!(now());
    task["version"] = json!(num(task, "version") + 1);
}
fn approve(board: &V, task: &V, v: &V) -> Res<u64> {
    if task["stage"] != "done"
        || !matches!(text(task, "status"), "open" | "failed")
        || field(task, "assignee")? != text(v, "destination")
        || board["wallet"] != v["wallet"]
        || num(task, "reward") != num(v, "reward")
    {
        return Err("Check the assignee, reward, sending wallet and task status");
    }
    bounded(task, "reward", 100_000_000)
}
fn pay(board: &V, task: &V, v: &V) -> Res {
    use lnbits::extension::utils_lightning as lightning;
    let sats = approve(board, task, v)?;
    let key = field(task, "id")?;
    let wallet = field(board, "wallet")?;
    let dest = field(task, "assignee")?;
    // Resolving an LNURL never spends. Only proceed with the exact decoded invoice.
    let offer = h::pay_lnurl(&h::PayLnurlRequest {
        wallet_id: wallet.into(),
        lnurl: dest.into(),
        amount: sats as f64,
        currency: "sat".into(),
        comment: None,
        description: APP.into(),
        max_sat: Some(sats),
        extra: vec![],
        fetch_only: true,
    });
    if !offer.ok {
        return Err("LNURL lookup failed. No payment submitted");
    }
    let bolt11 = offer.payment_request.ok_or("Missing LNURL invoice")?;
    let invoice = lightning::decode_invoice(&lightning::Invoice {
        bolt11: bolt11.clone(),
    });
    if !invoice.valid
        || invoice.amount_msat != Some(sats * 1000)
        || invoice.expires_at.unwrap_or_default() <= now()
    {
        return Err("Invalid or expired reward invoice");
    }
    let hash = invoice.payment_hash.ok_or("Missing invoice hash")?;
    tx(|t| {
        let mut row = get(O, key, Some(t))?;
        if row["version"] != task["version"] {
            return Err("Task changed");
        }
        let (_, used) = rows("attempts", json!({"hash":hash}), &V::Null, Some(t), 0)?;
        if used > 0 {
            return Err("Already attempted this invoice");
        }
        let attempt = json!({"id":id(),"wallet":wallet,"parent":key,"hash":hash,"destination":dest,"reward":sats,"started":now()});
        put("attempts", &attempt, Some(t))?;
        row["wallet"] = json!(wallet);
        row["hash"] = json!(hash);
        row["status"] = json!("uncertain");
        row["started"] = attempt["started"].clone();
        advance(&mut row);
        put(O, &row, Some(t))
    })?;
    let payment = h::pay_invoice(&h::PayInvoiceRequest {
        wallet_id: wallet.into(),
        payment_request: bolt11,
        max_sat: Some(sats),
        description: format!("Taskboard reward {key}"),
        extra: vec![
            ("task_id".into(), key.into()),
            ("board_id".into(), field(board, "id")?.into()),
        ],
    });
    if !payment.ok
        || payment.payment_hash.as_deref() != Some(&hash)
        || payment.amount_msat != sats * 1000
    {
        return Err("Payment unresolved. Check wallet history before taking any action");
    }
    finish(
        key,
        &hash,
        payment.status.as_deref(),
        payment.pending,
        payment.success,
    )
}
fn outcome(status: Option<&str>, pending: bool, success: bool) -> &'static str {
    match (status, pending, success) {
        (Some("success"), false, true) => "paid",
        (Some("failed"), false, false) => "failed",
        _ => "uncertain",
    }
}
fn finish(key: &str, hash: &str, status: Option<&str>, pending: bool, success: bool) -> Res {
    let next = outcome(status, pending, success);
    let row = change(O, key, |o| {
        if o["hash"] != hash || o["status"] != "uncertain" {
            return Err("Payment already processed");
        }
        o["status"] = json!(next);
        advance(o);
        Ok(())
    })?;
    Ok(task_view(&row))
}
fn reconcile(task: &V, v: &V) -> Res {
    let wallet = field(task, "wallet")?;
    let hash = field(task, "hash")?;
    let amount = num(task, "reward") * 1000;
    // refresh-payment reports an absolute amount. Require an outgoing, tagged
    // entry before using it, even when the pay call timed out.
    let history = h::list_payments(&h::ListPaymentsRequest {
        wallet_id: wallet.into(),
        limit: Some(100),
        cursor: v["cursor"].as_str().map(Into::into),
        from: Some(num(task, "started").saturating_sub(60) as u32),
        to: None,
        direction: Some("outgoing".into()),
        tag: Some(APP.into()),
        status: None,
    });
    if !history.items.iter().any(|p| {
        p.payment_hash == hash && p.amount_msat == -(amount as i64) && p.tag.as_deref() == Some(APP)
    }) {
        if let Some(cursor) = history.next_cursor {
            return Ok(json!({"cursor":cursor}));
        }
        return Err(
            "No matching outgoing payment. Leave this reward locked and check the sending wallet",
        );
    }
    let result = h::refresh_payment(&h::RefreshPaymentRequest {
        wallet_id: wallet.into(),
        checking_id: hash.into(),
    });
    if result.payment_hash != hash || result.amount_msat != amount {
        return Err("Payment mismatch. Check wallet");
    }
    finish(
        field(task, "id")?,
        hash,
        Some(&result.status),
        result.pending,
        result.success,
    )
}
#[test]
fn public_cannot_approve_payouts() {
    let e = json!({"publicTasks":true,"publicAssign":true});
    assert!(!allowed(&e, "pay", false));
    assert!(allowed(&e, "move", false));
    assert!(!allowed(&e, "delete", false));
    assert!(!allowed(&e, "reconcile", false));
}
#[test]
fn notes_are_independent_from_assignment() {
    let mut task = json!({"assignee":"alice","reward":10});
    let board = json!({"publicEdit":true});
    let v = json!({"stage":"done","reward":200,"notes":"finished","status":"paid"});
    update_fields(&mut task, &v, &board, false, false).unwrap();
    assert_eq!(
        task,
        json!({"assignee":"alice","reward":10,"notes":"finished","stage":"done"})
    );
    assert!(update_fields(&mut task, &json!({"assignee":""}), &board, false, false).is_err());
}
#[test]
fn require_exact_approval() {
    let board = json!({"wallet":"abc"});
    let task = json!({"stage":"done","status":"open","assignee":"alice","reward":21});
    let approval = json!({"wallet":"abc","destination":"alice","reward":21});
    assert_eq!(approve(&board, &task, &approval), Ok(21));
    for field in ["wallet", "destination", "reward"] {
        let mut bad = approval.clone();
        bad[field] = V::Null;
        assert!(approve(&board, &task, &bad).is_err());
    }
    for status in ["paid", "uncertain", "complete"] {
        let mut bad = task.clone();
        bad["status"] = json!(status);
        assert!(approve(&board, &bad, &approval).is_err());
    }
}
#[test]
fn ambiguous_results_stay_locked() {
    assert_eq!(outcome(None, false, false), "uncertain");
    assert_eq!(outcome(Some("success"), true, true), "uncertain");
    assert_eq!(outcome(Some("failed"), false, true), "uncertain");
    assert_eq!(outcome(Some("failed"), false, false), "failed");
    assert_eq!(outcome(Some("success"), false, true), "paid");
    let public = task_view(&json!({"hash":"private","wallet":"do not share"}));
    assert!(public.get("hash").is_none() && public.get("wallet").is_none());
}
