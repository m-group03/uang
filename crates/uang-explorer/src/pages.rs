//! Isi setiap halaman. Semua teks yang masuk ke HTML melewati [`esc`].

use serde_json::{json, Value};
use uang_consensus::{subsidy::{block_subsidy, max_supply_at}, ChainParams};
use uang_core::{Hash256, COIN};
use uang_crypto::Address;
use uang_rpc::{CallError, Client};

use crate::monitor::Monitor;

const CSS: &str = include_str!("../../../apps/explorer/gaya.css");
const JS: &str = include_str!("../../../apps/explorer/periksa.js");
const ICON: &str = include_str!("../../../apps/explorer/ikon.svg");
/// Baris per halaman di semua daftar.
pub const PER_PAGE: u32 = 50;

pub struct Page {
    pub status: &'static str,
    pub kind: &'static str,
    pub body: String,
    pub location: Option<String>,
    /// Berkas tetap yang boleh disimpan browser.
    pub fixed: bool,
}

enum Fail {
    Missing(&'static str),
    Node(CallError),
}
impl From<CallError> for Fail {
    fn from(e: CallError) -> Self {
        Self::Node(e)
    }
}
type Html = Result<Page, Fail>;

fn file(kind: &'static str, body: &str) -> Page {
    Page { status: "200 OK", kind, body: body.into(), location: None, fixed: true }
}
pub fn problem(status: &'static str, text: &str) -> Page {
    Page { status, ..page("", "Tidak bisa ditampilkan", &format!("<h1>Tidak bisa ditampilkan</h1><p>{}</p><p><a href=\"/\">Kembali ke halaman utama</a></p>", esc(text))) }
}
pub fn busy() -> Page {
    problem("503 Service Unavailable", "Terlalu banyak pengunjung saat ini. Coba lagi sebentar.")
}

pub fn route(p: &ChainParams, m: Option<&Monitor>, target: &str, client: impl Fn() -> Result<Client, String>) -> Page {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    match path {
        "/gaya.css" => return file("text/css; charset=utf-8", CSS),
        "/periksa.js" => return file("text/javascript; charset=utf-8", JS),
        "/ikon.svg" => return file("image/svg+xml", ICON),
        _ => {}
    }
    let c = match client() {
        Ok(c) => c,
        Err(_) => return problem("502 Bad Gateway", "Full node di belakang explorer ini sedang tidak berjalan."),
    };
    let parts: Vec<_> = path.trim_matches('/').split('/').collect();
    let r = match parts[..] {
        [""] => home(p, &c, m.is_some()),
        ["blok"] => blocks(&c, param(query, "dari")),
        ["blok", id] => block(p, &c, id, param(query, "hal")),
        ["tx", id] => transaction(p, &c, id, param(query, "hal")),
        ["bukti", id] => proof(&c, id),
        ["alamat", a] => address(p, &c, a, param(query, "hal")),
        ["mempool"] => mempool(&c, param(query, "hal")),
        ["suplai"] => supply(p, &c),
        ["pantau.json"] => monitor_json(&c, query),
        ["jaringan"] => m.map_or(Err(Fail::Missing("Pemantauan jaringan tidak aktif di explorer ini.")), |m| Ok(network(m))),
        ["cari"] => search(p, &c, query),
        _ => Err(Fail::Missing("Halaman ini tidak ada.")),
    };
    match r {
        Ok(p) => p,
        Err(Fail::Missing(m)) => problem("404 Not Found", m),
        // Node menjawab dengan "parameter salah": yang dicari tidak ada.
        Err(Fail::Node(CallError { code: Some(-32602), message })) => problem("404 Not Found", &message),
        Err(Fail::Node(CallError { code: Some(_), message })) => problem("500 Internal Server Error", &message),
        Err(Fail::Node(_)) => problem("502 Bad Gateway", "Full node di belakang explorer ini tidak menjawab."),
    }
}

// ---- pembantu ----

pub fn esc(s: &str) -> String {
    s.chars().fold(String::with_capacity(s.len()), |mut o, c| {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
        o
    })
}
fn text(v: &Value) -> String {
    esc(v.as_str().unwrap_or_default())
}
fn int(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}
/// Angka dari query; yang tidak sah dianggap tidak ada.
fn param(query: &str, name: &str) -> Option<u32> {
    raw_param(query, name)?.parse().ok()
}
fn raw_param<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query.split('&').filter_map(|kv| kv.split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v)
}
/// Angka dengan titik pemisah ribuan.
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            o.push('.');
        }
        o.push(c);
    }
    o
}
/// Nilai penuh tanpa pembulatan, dengan tulisan Indonesia: `1.234,5`.
pub fn amount(sen: u64) -> String {
    let frac = format!("{:08}", sen % COIN);
    let frac = frac.trim_end_matches('0');
    let whole = thousands(sen / COIN);
    if frac.is_empty() { whole } else { format!("{whole},{frac}") }
}
fn signed(sen: i64) -> String {
    let (class, sign) = if sen < 0 { ("keluar", "−") } else { ("masuk", "+") };
    format!("<span class=\"{class}\">{sign}{}</span>", amount(sen.unsigned_abs()))
}
/// Waktu UTC; skrip menggantinya dengan jam setempat pembaca.
fn time(unix: u64) -> String {
    let (days, s) = ((unix / 86_400) as i64, unix % 86_400);
    // Algoritma `civil_from_days` (Howard Hinnant), untuk tanggal sejak 1970.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    let (h, mi, s) = (s / 3600, s / 60 % 60, s % 60);
    format!("<time datetime=\"{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z\">{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC</time>")
}
fn duration(s: u64) -> String {
    match s {
        0..=119 => format!("{s} detik"),
        120..=7199 => format!("{} menit", s / 60),
        7200..=172_799 => format!("{} jam", s / 3600),
        _ => format!("{} hari", s / 86_400),
    }
}
fn short(h: &str) -> String {
    if h.len() < 24 { h.into() } else { format!("{}…{}", &h[..12], &h[h.len() - 6..]) }
}
fn link(kind: &str, id: &Value) -> String {
    let id = text(id);
    format!("<a class=\"kode\" href=\"/{kind}/{id}\" title=\"{id}\">{}</a>", short(&id))
}
fn link_full(kind: &str, id: &Value) -> String {
    let id = text(id);
    format!("<a class=\"kode\" href=\"/{kind}/{id}\">{id}</a>")
}
fn height_link(h: &Value) -> String {
    let h = int(h);
    format!("<a href=\"/blok/{h}\">{}</a>", thousands(h))
}
fn facts(rows: &[(&str, String)]) -> String {
    let rows: String = rows.iter().map(|(k, v)| format!("<div><dt>{k}</dt><dd>{v}</dd></div>")).collect();
    format!("<dl>{rows}</dl>")
}
/// Tabel yang di layar sempit berubah menjadi baris berlabel.
fn table(head: &[&str], rows: &[Vec<String>], empty: &str) -> String {
    if rows.is_empty() {
        return format!("<p class=\"kosong\">{empty}</p>");
    }
    let th: String = head.iter().map(|h| format!("<th>{h}</th>")).collect();
    let tr: String = rows
        .iter()
        .map(|r| format!("<tr>{}</tr>", r.iter().zip(head).map(|(c, h)| format!("<td data-l=\"{h}\"><div>{c}</div></td>")).collect::<String>()))
        .collect();
    format!("<table><thead><tr>{th}</tr></thead><tbody>{tr}</tbody></table>")
}
/// Tautan antarhalaman (mulai 1); kosong bila semuanya muat di satu halaman.
fn pager(base: &str, page: u32, total: u64) -> String {
    let last = total.div_ceil(u64::from(PER_PAGE)).max(1);
    if last == 1 {
        return String::new();
    }
    let go = |n: u64, t: &str| format!("<a href=\"{base}?hal={n}\">{t}</a>");
    let page = u64::from(page);
    let mut o = String::from("<nav class=\"halaman\">");
    if page > 1 {
        o += &go(page - 1, "Sebelumnya");
    }
    o += &format!("<span>Halaman {} dari {}</span>", thousands(page), thousands(last));
    if page < last {
        o += &go(page + 1, "Berikutnya");
    }
    o + "</nav>"
}
fn slice(v: &Value, page: u32) -> impl Iterator<Item = (usize, &Value)> {
    let skip = (page as usize - 1) * PER_PAGE as usize;
    v.as_array().into_iter().flatten().enumerate().skip(skip).take(PER_PAGE as usize)
}
fn len(v: &Value) -> u64 {
    v.as_array().map_or(0, |a| a.len() as u64)
}
fn hash(s: &str) -> Result<String, Fail> {
    Hash256::from_hex(s).map(|h| h.to_string()).ok_or(Fail::Missing("Hash harus 64 karakter heksadesimal."))
}

fn page(band: &str, title: &str, body: &str) -> Page {
    let body = format!(
        "<!DOCTYPE html><html lang=\"id\"><head><meta charset=\"utf-8\"><title>{title} · Explorer UANG</title>\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><link rel=\"icon\" href=\"/ikon.svg\">\
<link rel=\"stylesheet\" href=\"/gaya.css\"><script src=\"/periksa.js\" defer></script></head><body>\
<header><a class=\"merek\" href=\"/\">UANG <span>explorer</span></a>\
<nav><a href=\"/blok\">Blok</a><a href=\"/mempool\">Mempool</a><a href=\"/suplai\">Suplai</a></nav>\
<form action=\"/cari\" role=\"search\"><input id=\"q\" name=\"q\" aria-label=\"Cari\" placeholder=\"Tinggi, hash, atau alamat\" autocomplete=\"off\" spellcheck=\"false\" required><button>Cari</button></form></header>\
{band}<main>{body}</main>\
<footer>Dibaca langsung dari satu full node. Jaringan uji: koin di sini tidak bernilai. \
Untuk kepastian, cocokkan hash dengan node Anda sendiri.</footer></body></html>"
    );
    Page { status: "200 OK", kind: "text/html; charset=utf-8", body, location: None, fixed: false }
}

// ---- halaman ----

const BLOCK_HEAD: [&str; 6] = ["Tinggi", "Waktu", "Hash", "Transaksi", "Ukuran", "Hadiah (UANG)"];
fn block_row(b: &Value) -> Vec<String> {
    vec![height_link(&b["height"]), time(int(&b["time"])), link("blok", &b["hash"]), thousands(int(&b["count"])), size(int(&b["size"])), amount(int(&b["reward"]))]
}
fn size(b: u64) -> String {
    if b < 10_000 { format!("{} byte", thousands(b)) } else { format!("{} kB", thousands(b / 1000)) }
}

/// Jarak waktu antarblok sebagai batang, dengan garis target.
fn rhythm(blocks: &[Value], target: u64) -> String {
    let pairs: Vec<_> = blocks.windows(2).rev().map(|w| (int(&w[0]["height"]), int(&w[0]["time"]).saturating_sub(int(&w[1]["time"])))).collect();
    if pairs.len() < 2 {
        return String::new();
    }
    // Skala mengikuti data, paling tinggi empat kali target; yang lebih lama dipotong dan ditandai.
    let top = (pairs.iter().map(|p| p.1).max().unwrap_or(0) * 5 / 4).clamp(4, target * 4);
    let bars: String = pairs
        .iter()
        .enumerate()
        .map(|(i, (h, s))| {
            let y = (s * 100 / top).clamp(2, 100);
            let class = if *s > top { " class=\"lama\"" } else { "" };
            format!("<a href=\"/blok/{h}\"><title>Blok {}: {} setelah blok sebelumnya</title><rect{class} x=\"{}\" y=\"{}\" width=\"8\" height=\"{y}\"/></a>", thousands(*h), duration(*s), i * 10 + 1, 100 - y)
        })
        .collect();
    let w = pairs.len() * 10;
    let (line, note) = if target <= top {
        let y = 100 - target * 100 / top;
        (format!("<line x1=\"0\" x2=\"{w}\" y1=\"{y}\" y2=\"{y}\"/>"), format!("Garis menandai target {}.", duration(target)))
    } else {
        (String::new(), format!("Targetnya {}, jadi difficulty sedang naik.", duration(target)))
    };
    let avg = pairs.iter().map(|p| p.1).sum::<u64>() / pairs.len() as u64;
    format!(
        "<figure><svg viewBox=\"0 0 {w} 100\" preserveAspectRatio=\"none\" role=\"img\" aria-label=\"Jarak waktu {n} blok terakhir\">{bars}{line}</svg><figcaption>Jarak waktu {n} blok terakhir, rata-rata {}. {note}</figcaption></figure>",
        duration(avg),
        n = pairs.len()
    )
}

fn home(p: &ChainParams, c: &Client, watching: bool) -> Html {
    let i = c.call("getinfo", Value::Null)?;
    let n = c.call("getnetwork", Value::Null)?;
    let list = c.call("listblocks", json!({ "count": 41 }))?;
    let list = list.as_array().cloned().unwrap_or_default();
    let warn = if n["syncing"] == true { "<p class=\"awas\">Node ini masih menyinkronkan. Blok terbaru mungkin belum tampil.</p>" } else { "" };
    let band = format!(
        "<section class=\"pita\"><div><p>Tinggi blok, {}</p><p class=\"besar\">{}</p><p>{}</p></div>{}</section>",
        esc(p.name),
        height_link(&i["height"]),
        time(int(&i["tip_time"])),
        rhythm(&list, p.block_time)
    );
    let (supply, max) = (int(&i["supply"]), 21_000_000 * COIN);
    let rows: Vec<_> = list.iter().take(12).map(block_row).collect();
    let body = format!(
        "{warn}<h1 class=\"kecil\">Keadaan jaringan</h1>{}<h2>Blok terbaru</h2>{}<p><a href=\"/blok\">Semua blok</a></p>",
        facts(&[
            ("Beredar", format!("{} UANG <small>dari paling banyak {}</small>", amount(supply), amount(max))),
            ("Hadiah blok berikutnya", format!("{} UANG", amount(int(&i["next_subsidy"])))),
            ("Difficulty", format!("{:.2}", i["difficulty"].as_f64().unwrap_or(0.0)).replace('.', ",")),
            ("Menunggu di mempool", format!("<a href=\"/mempool\">{} transaksi</a>", thousands(int(&i["mempool"])))),
            ("Koin belum dibelanjakan", thousands(int(&i["utxo_count"]))),
            ("Peer node ini", format!("{}{}", thousands(len(&n["peers"])), if watching { ", <a href=\"/jaringan\">pantau jaringan</a>" } else { "" })),
        ]),
        table(&BLOCK_HEAD, &rows, "")
    );
    Ok(page(&band, "Beranda", &body))
}

fn blocks(c: &Client, from: Option<u32>) -> Html {
    let v = c.call("listblocks", json!({ "from": from.unwrap_or(u32::MAX), "count": PER_PAGE }))?;
    let list = v.as_array().cloned().unwrap_or_default();
    let (top, low) = (list.first().map_or(0, |b| int(&b["height"])), list.last().map_or(0, |b| int(&b["height"])));
    let tip = top + list.first().map_or(1, |b| int(&b["confirmations"])) - 1;
    let mut nav = String::from("<nav class=\"halaman\">");
    if top < tip {
        nav += &format!("<a href=\"/blok?dari={}\">Lebih baru</a>", (top + u64::from(PER_PAGE)).min(tip));
    }
    if low > 0 {
        nav += &format!("<a href=\"/blok?dari={}\">Lebih lama</a>", low - 1);
    }
    let rows: Vec<_> = list.iter().map(block_row).collect();
    let title = format!("Blok {} sampai {}", thousands(low), thousands(top));
    Ok(page("", &title, &format!("<h1>{title}</h1>{}{nav}</nav>", table(&BLOCK_HEAD, &rows, ""))))
}

fn block(p: &ChainParams, c: &Client, id: &str, hal: Option<u32>) -> Html {
    let h = match id.parse::<u32>() {
        Ok(n) if id.len() <= 10 => c.call("getblockhash", json!({ "height": n }))?,
        _ => json!(hash(id)?),
    };
    let b = c.call("getblock", json!({ "hash": h }))?;
    let height = int(&b["height"]);
    let txs = &b["transactions"];
    let hal = hal.unwrap_or(1).max(1);
    let rows: Vec<_> = slice(txs, hal)
        .map(|(n, t)| {
            let out: u64 = t["outputs"].as_array().into_iter().flatten().map(|o| int(&o["value"])).sum();
            let kind = if t["coinbase"] == true { "Hadiah penambang".into() } else { format!("{} masukan", len(&t["inputs"])) };
            vec![thousands(n as u64 + 1), link("tx", &t["txid"]), kind, format!("{} tujuan", len(&t["outputs"])), amount(out)]
        })
        .collect();
    let reward: u64 = txs[0]["outputs"].as_array().into_iter().flatten().map(|o| int(&o["value"])).sum();
    let subsidy = block_subsidy(p, height as u32);
    let state = if b["active"] == true {
        format!("{} konfirmasi", thousands(int(&b["confirmations"])))
    } else {
        "<strong class=\"keluar\">Bukan bagian dari rantai utama</strong>".into()
    };
    let around = format!(
        "<nav class=\"halaman\">{}{}</nav>",
        if height > 0 { format!("<a href=\"/blok/{}\">Blok {}</a>", text(&b["previous"]), thousands(height - 1)) } else { String::new() },
        if int(&b["confirmations"]) > 1 { format!("<a href=\"/blok/{}\">Blok {}</a>", height + 1, thousands(height + 1)) } else { String::new() }
    );
    let title = format!("Blok {}", thousands(height));
    let hash = text(&b["hash"]);
    let body = format!(
        "<h1>{title}</h1>{}<h2>{} transaksi</h2>{}{}{around}",
        facts(&[
            ("Hash", format!("<span class=\"kode\">{hash}</span>")),
            ("Status", state),
            ("Waktu", time(int(&b["time"]))),
            ("Hadiah penambang", format!("{} UANG <small>subsidi paling banyak {}, sisanya biaya transaksi</small>", amount(reward), amount(subsidy))),
            ("Ukuran", size(int(&b["size"]))),
            ("Target ringkas", format!("<span class=\"kode\">{}</span>", text(&b["bits"]))),
            ("Nonce", format!("<span class=\"kode\">{}</span>", text(&b["nonce"]))),
            ("Akar transaksi", format!("<span class=\"kode\">{}</span>", text(&b["tx_root"]))),
            ("Akar tanda tangan", format!("<span class=\"kode\">{}</span>", text(&b["witness_root"]))),
        ]),
        thousands(len(txs)),
        table(&["No.", "Id transaksi", "Dari", "Ke", "Jumlah (UANG)"], &rows, "Tidak ada transaksi di halaman ini."),
        pager(&format!("/blok/{hash}"), hal, len(txs)),
    );
    Ok(page("", &title, &body))
}

fn transaction(p: &ChainParams, c: &Client, id: &str, hal: Option<u32>) -> Html {
    let id = hash(id)?;
    let t = c.call("gettransaction", json!({ "txid": id, "prevouts": true }))?;
    let hal = hal.unwrap_or(1).max(1);
    let (inputs, outputs) = (&t["inputs"], &t["outputs"]);
    let sum = |v: &Value| v.as_array().into_iter().flatten().map(|o| o["value"].as_u64()).sum::<Option<u64>>();
    let sent = sum(outputs).unwrap_or(0);
    let coinbase = t["coinbase"] == true;
    let confirmed = t["block"].is_string();
    let mut rows = vec![("Id transaksi", format!("<span class=\"kode\">{id}</span>"))];
    if confirmed {
        rows.push(("Status", format!("{} konfirmasi", thousands(int(&t["confirmations"])))));
        rows.push(("Blok", height_link(&t["height"])));
        rows.push(("Waktu blok", time(int(&t["time"]))));
    } else {
        rows.push(("Status", "<strong class=\"keluar\">Belum masuk blok</strong>. Jangan dianggap sudah dibayar.".into()));
    }
    rows.push(("Jumlah keluar", format!("{} UANG", amount(sent))));
    if !coinbase {
        let fee = sum(inputs).and_then(|i| i.checked_sub(sent));
        rows.push(("Biaya", fee.map_or("tidak diketahui".into(), |f| format!("{} UANG", amount(f)))));
        let algs = t["algorithms"].as_array().into_iter().flatten().map(int).collect::<std::collections::BTreeSet<_>>();
        let names: Vec<_> = algs.iter().map(|a| match a { 1 => "ML-DSA-65", 2 => "SLH-DSA-SHAKE-128s", _ => "lain" }).collect();
        rows.push(("Tanda tangan", names.join(", ")));
    } else {
        rows.push(("Bisa dipakai setelah", format!("{} blok", p.coinbase_maturity)));
    }
    rows.push(("Ukuran", size(int(&t["size"]))));
    if int(&t["lock_height"]) > 0 {
        rows.push(("Terkunci sampai tinggi", thousands(int(&t["lock_height"]))));
    }
    let ins: Vec<_> = slice(inputs, hal)
        .map(|(_, i)| {
            let from = if i["address"].is_string() { link("alamat", &i["address"]) } else { "tidak diketahui".into() };
            vec![format!("{} no. {}", link("tx", &i["txid"]), int(&i["index"])), from, i["value"].as_u64().map_or("?".into(), amount)]
        })
        .collect();
    let outs: Vec<_> = slice(outputs, hal)
        .map(|(n, o)| {
            // Atribut data dipakai skrip untuk mencocokkan halaman ini dengan isi yang di-hash.
            let cell = format!("<span data-n=\"{n}\" data-sen=\"{}\" data-alamat=\"{}\">{}</span>", int(&o["value"]), text(&o["address"]), amount(int(&o["value"])));
            vec![n.to_string(), link("alamat", &o["address"]), cell]
        })
        .collect();
    let from = if coinbase { "<p>Koin baru dan biaya transaksi dari blok ini.</p>".into() } else { table(&["Koin asal", "Alamat", "Jumlah (UANG)"], &ins, "Tidak ada lagi di halaman ini.") };
    let check = if confirmed {
        format!(
            "<section id=\"periksa\" data-tx=\"{id}\"><h2>Periksa sendiri</h2><p>Browser Anda dapat menghitung ulang hash dari transaksi ini sampai ke bloknya, tanpa mempercayai hasil hitungan server.</p>\
<button type=\"button\" hidden>Periksa di browser ini</button><ol></ol><noscript><p>Pemeriksaan ini butuh JavaScript.</p></noscript></section>"
        )
    } else {
        String::new()
    };
    let total = len(inputs).max(len(outputs));
    let body = format!(
        "<h1>Transaksi</h1>{}<div class=\"dua\"><section><h2>Dari</h2>{from}</section><section><h2>Ke</h2>{}</section></div>{}{check}",
        facts(&rows),
        table(&["No.", "Alamat", "Jumlah (UANG)"], &outs, "Tidak ada lagi di halaman ini."),
        pager(&format!("/tx/{id}"), hal, total)
    );
    Ok(page("", "Transaksi", &body))
}

/// Bahan pemeriksaan untuk skrip di browser, atau untuk alat lain.
fn proof(c: &Client, id: &str) -> Html {
    let t = c.call("gettransaction", json!({ "txid": hash(id)? }))?;
    if !t["block"].is_string() {
        return Err(Fail::Missing("Transaksi ini belum masuk blok."));
    }
    let pick: serde_json::Map<_, _> = ["txid", "core", "proof", "header", "block", "height"].iter().map(|k| (k.to_string(), t[*k].clone())).collect();
    Ok(Page { status: "200 OK", kind: "application/json", body: Value::Object(pick).to_string(), location: None, fixed: false })
}

fn address(p: &ChainParams, c: &Client, a: &str, hal: Option<u32>) -> Html {
    let Ok(parsed) = Address::decode(a, p.hrp) else { return Err(Fail::Missing("Alamat ini tidak sah. Periksa salah ketik.")) };
    let a = parsed.encode(p.hrp);
    let hal = hal.unwrap_or(1).max(1);
    let v = c.call("getaddress", json!({ "address": a, "skip": (hal - 1).saturating_mul(PER_PAGE), "count": PER_PAGE }))?;
    let rows: Vec<_> = v["transactions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| vec![height_link(&t["height"]), link("tx", &t["txid"]), signed(t["delta"].as_i64().unwrap_or(0))])
        .collect();
    let body = format!(
        "<h1>Alamat</h1><p class=\"kode judul\">{a}</p>{}<h2>Riwayat</h2>{}{}<p class=\"catatan\">Hanya transaksi yang sudah masuk blok. Siapa pun dapat melihat halaman ini, jadi pakai alamat baru untuk setiap penerimaan.</p>",
        facts(&[("Saldo", format!("{} UANG", amount(int(&v["balance"])))), ("Jumlah transaksi", thousands(int(&v["count"])))]),
        table(&["Blok", "Id transaksi", "Perubahan (UANG)"], &rows, "Belum ada transaksi untuk alamat ini."),
        pager(&format!("/alamat/{a}"), hal, int(&v["count"]))
    );
    Ok(page("", "Alamat", &body))
}

fn mempool(c: &Client, hal: Option<u32>) -> Html {
    let v = c.call("getmempool", Value::Null)?;
    let hal = hal.unwrap_or(1).max(1);
    let rows: Vec<_> = slice(&v, hal).map(|(n, id)| vec![thousands(n as u64 + 1), link_full("tx", id)]).collect();
    let body = format!(
        "<h1>{} transaksi menunggu</h1><p>Diurutkan seperti penambang memilihnya: biaya per byte tertinggi lebih dulu. Isi mempool bisa berbeda di setiap node.</p>{}{}",
        thousands(len(&v)),
        table(&["Urutan", "Id transaksi"], &rows, "Mempool kosong."),
        pager("/mempool", hal, len(&v))
    );
    Ok(page("", "Mempool", &body))
}

fn supply(p: &ChainParams, c: &Client) -> Html {
    let i = c.call("getinfo", Value::Null)?;
    let (height, have, cap) = (int(&i["height"]) as u32, int(&i["supply"]), int(&i["supply_limit_now"]));
    let verdict = if have <= cap { "Sesuai aturan: koin yang ada tidak melebihi rumus penerbitan." } else { "<strong class=\"keluar\">MELEBIHI BATAS. Ada yang salah pada node ini.</strong>" };
    let mut rows = vec![];
    let mut from = 1u32;
    while rows.len() < 6 {
        let reward = block_subsidy(p, from);
        // Cari blok terakhir dengan hadiah yang sama.
        let (mut lo, mut hi) = (from, from.saturating_add(100_000_000));
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            if block_subsidy(p, mid) == reward { lo = mid } else { hi = mid }
        }
        let now = if (from..=lo).contains(&height.max(1)) { " <strong>sekarang</strong>" } else { "" };
        rows.push(vec![format!("{} sampai {}{now}", thousands(from.into()), thousands(lo.into())), amount(reward), amount(max_supply_at(p, lo))]);
        from = lo + 1;
    }
    let max = 21_000_000 * COIN;
    let body = format!(
        "<h1>{} UANG beredar</h1><progress max=\"{max}\" value=\"{have}\"></progress><p>{verdict}</p>{}<h2>Jadwal penerbitan</h2>{}<p class=\"catatan\">Hadiah terus dibelah dua sampai habis. Angka beredar dijaga node dari semua koin yang belum dibelanjakan; hitung ulang sendiri dari genesis dengan <code>uang-miner status</code>.</p>",
        amount(have),
        facts(&[
            ("Batas menurut rumus di tinggi ini", format!("{} UANG", amount(cap))),
            ("Batas selamanya", format!("{} UANG", amount(max))),
            ("Sudah terbit", format!("{:.4}%", have as f64 * 100.0 / max as f64).replace('.', ",")),
        ]),
        table(&["Blok", "Hadiah per blok", "Total sampai akhir masa"], &rows, "")
    );
    Ok(page("", "Suplai", &body))
}

fn search(p: &ChainParams, c: &Client, query: &str) -> Html {
    // Yang bisa dicari hanya huruf dan angka, jadi sisanya (spasi, titik ribuan) dibuang.
    let raw = raw_param(query, "q").unwrap_or_default().replace("%20", "").replace("%2C", "");
    let q: String = raw.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    let go = |to: String| Ok(Page { status: "303 See Other", kind: "text/plain", body: String::new(), location: Some(to), fixed: false });
    if q.len() <= 10 && q.parse::<u32>().is_ok() {
        return go(format!("/blok/{q}"));
    }
    if Address::decode(&q, p.hrp).is_ok() {
        return go(format!("/alamat/{q}"));
    }
    if let Some(h) = Hash256::from_hex(&q) {
        let known = |r: Result<Value, CallError>| match r {
            Ok(_) => Ok(true),
            Err(e) if e.code == Some(-32602) => Ok(false),
            Err(e) => Err(Fail::Node(e)),
        };
        if known(c.call("getheader", json!({ "hash": h.to_string() })))? {
            return go(format!("/blok/{h}"));
        }
        if known(c.call("gettransaction", json!({ "txid": h.to_string() })))? {
            return go(format!("/tx/{h}"));
        }
    }
    Err(Fail::Missing("Tidak ditemukan. Masukkan tinggi blok, hash blok, id transaksi, atau alamat lengkap."))
}

/// Keadaan node ini untuk pemantau di komputer lain.
fn monitor_json(c: &Client, query: &str) -> Html {
    let since: u64 = raw_param(query, "sejak").and_then(|s| s.parse().ok()).unwrap_or(0);
    let v = c.call("getmonitor", json!({ "since": since }))?;
    Ok(Page { status: "200 OK", kind: "application/json", body: v.to_string(), location: None, fixed: false })
}

fn network(m: &Monitor) -> Page {
    let r = m.report();
    let ms = |v: Option<u64>| v.map_or("belum ada".into(), |v| if v < 10_000 { format!("{} ms", thousands(v)) } else { format!("{} detik", thousands(v / 1000)) });
    let percent = |a: u64, b: u64| if b == 0 { "–".into() } else { format!("{:.2}%", a as f64 * 100.0 / b as f64).replace('.', ",") };
    let up = r.nodes.iter().filter(|n| n.up).count();
    let rows: Vec<_> = r
        .nodes
        .iter()
        .map(|n| {
            let state = if !n.up {
                format!("<strong class=\"keluar\">Mati</strong>, terakhir {}", time(n.last_ok_ms / 1000))
            } else if n.clock_off_ms.abs() > 1000 {
                format!("<strong class=\"keluar\">Jam meleset {} ms</strong>", n.clock_off_ms)
            } else if n.agrees {
                "<span class=\"masuk\">Sehat</span>".into()
            } else {
                "<strong class=\"keluar\">Berbeda ujung</strong>".into()
            };
            vec![esc(&n.name), state, thousands(n.height.into()), duration(n.uptime), percent(n.ok, n.samples), n.restarts.to_string(), n.memory_kb.map_or("–".into(), |k| format!("{} MB", thousands(k / 1024)))]
        })
        .collect();
    let depths: Vec<_> = r.reorgs.iter().map(|(d, n)| vec![format!("{d} blok"), thousands(*n)]).collect();
    let title = format!("{up} dari {} node menyala", r.nodes.len());
    let body = format!(
        "<h1>{title}</h1>{}<h2>Node</h2>{}<h2>Reorganisasi</h2>{}<p class=\"catatan\">Diukur setiap menit sejak {}. Waktu sebar dihitung dari node pertama yang memiliki blok sampai node lain selesai memvalidasinya, menurut jam masing-masing node. Pastikan jam semua node disinkronkan.</p>",
        facts(&[
            ("Waktu sebar blok, tengah", ms(r.delay(50))),
            ("90% lebih cepat dari", ms(r.delay(90))),
            ("99% lebih cepat dari", ms(r.delay(99))),
            ("Blok terukur", thousands(r.blocks)),
            ("Rata-rata jarak blok", r.interval.map_or("belum ada".into(), duration)),
            ("Blok yang kalah", format!("{} ({})", thousands(r.stale), percent(r.stale, r.blocks + r.stale))),
        ]),
        table(&["Node", "Keadaan", "Tinggi", "Menyala", "Terjangkau", "Berhenti", "Memori"], &rows, "Belum ada node yang terpantau."),
        table(&["Kedalaman", "Kejadian"], &depths, "Belum pernah terjadi."),
        time(r.since_ms / 1000),
    );
    page("", &title, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angka_ditulis_penuh() {
        assert_eq!(amount(0), "0");
        assert_eq!(amount(1), "0,00000001");
        assert_eq!(amount(1_234_567 * COIN + COIN / 2), "1.234.567,5");
        assert_eq!(signed(-5), "<span class=\"keluar\">−0,00000005</span>");
        assert_eq!(signed(i64::MIN), format!("<span class=\"keluar\">−{}</span>", amount(1 << 63)));
    }
    #[test]
    fn tanggal_benar_di_sekitar_kabisat() {
        for (t, s) in [(0, "1970-01-01 00:00:00"), (951_782_399, "2000-02-28 23:59:59"), (951_782_400, "2000-02-29 00:00:00"), (1_798_502_400, "2026-12-29 00:00:00"), (4_107_542_400, "2100-03-01 00:00:00")] {
            assert!(time(t).contains(s), "{t}: {}", time(t));
        }
    }
    #[test]
    fn teks_asing_tidak_menjadi_html() {
        assert_eq!(esc("<a href='x'>&\""), "&lt;a href=&#39;x&#39;&gt;&amp;&quot;");
    }
}
