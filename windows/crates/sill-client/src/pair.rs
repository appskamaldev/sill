//! Pairing by the host's 12-digit code (upstream `Pairing.swift`; the iOS client's "Add a Mac…",
//! Type address and code): one connection with ALPN `sill-pair/1`, any host key (the proofs bind
//! both keys), the code key PBKDF2-derived from the code and the host's fingerprint, kind 19 with
//! proof_D out, kind 20 back with proof_M, checked, then the host is remembered with its pin.

use crate::macs::{self, PairedMac};
use sill_pairing::{base64url, code, proof, spki, PairLink, PAIRING_ALPN};
use sill_store::Store;
use sill_wire::{decode, encode, FrameReader, Kind, Limits, Message, PairRequest, PairResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// What a refusal means, in words (upstream's reasons, `PairResult`).
pub fn refusal_words(r: &PairResult) -> String {
    match r.reason.as_deref() {
        Some(PairResult::CODE) => match r.tries_left {
            Some(n) => format!("wrong code ({n} tr{} left)", if n == 1 { "y" } else { "ies" }),
            None => "wrong code".into(),
        },
        Some(PairResult::CLOSED) => "the host's pairing window is not open".into(),
        Some(PairResult::EXPIRED) => "the pairing window expired".into(),
        Some(PairResult::STOPPED) => "pairing stopped after too many wrong codes".into(),
        Some(PairResult::BUSY) => "the host is pairing another device; try again".into(),
        Some(PairResult::LOCKED) => "the host's screen is locked".into(),
        Some(other) => format!("refused ({other})"),
        None => "refused".into(),
    }
}

/// Pairs with the host at `host:port` by `typed_code`. `name` and `model` are how the host lists
/// this device. Returns the remembered host.
pub async fn with_code(
    store: &Store,
    host: &str,
    port: u16,
    typed_code: &str,
    name: &str,
    model: &str,
) -> Result<PairedMac, String> {
    let code = code::check(typed_code).map_err(|e| format!("that code does not look right ({e:?})"))?;
    let identity = store.identity().map_err(|e| format!("this device's key: {e}"))?;
    let device_fp = identity.fingerprint();
    let (mut tls, mac_fp) = crate::tls::connect(&identity, host, port, PAIRING_ALPN, None).await?;
    // 600,000 rounds of PBKDF2: a moment, off the async threads.
    let key = tokio::task::spawn_blocking(move || proof::code_key(&code, &mac_fp))
        .await
        .map_err(|e| e.to_string())?
        .ok_or("the code key could not be derived")?;
    exchange(store, &mut tls, &key, PairRequest::CODE, device_fp, mac_fp, host, port, name, model).await
}

/// Pairs by a `sill://pair` link (the QR code's path): the host's key pinned to the link's `k`,
/// the link's secret as the proofs' key; the link's addresses tried in order (or `address`).
pub async fn with_link(
    store: &Store,
    url: &str,
    address: Option<(String, u16)>,
    name: &str,
    model: &str,
) -> Result<PairedMac, String> {
    let link = PairLink::parse(url).map_err(|e| format!("not a Sill pairing link ({e:?})"))?;
    let pin: [u8; 32] = link.fingerprint.clone().try_into().map_err(|_| "the link's key is malformed")?;
    let identity = store.identity().map_err(|e| format!("this device's key: {e}"))?;
    let device_fp = identity.fingerprint();
    let targets: Vec<(String, u16)> = match address {
        Some(a) => vec![a],
        None => link.addresses.iter().map(|a| (a.host.clone(), a.port.unwrap_or(link.port))).collect(),
    };
    if targets.is_empty() {
        return Err("the link names no address: type the computer's address".into());
    }
    let mut last = String::new();
    for (host, port) in targets {
        match crate::tls::connect(&identity, &host, port, PAIRING_ALPN, Some(pin)).await {
            Ok((mut tls, mac_fp)) => {
                return exchange(
                    store,
                    &mut tls,
                    &link.secret,
                    PairRequest::QR,
                    device_fp,
                    mac_fp,
                    &host,
                    port,
                    name,
                    model,
                )
                .await;
            }
            Err(e) => last = format!("{host}:{port}: {e}"),
        }
    }
    Err(last)
}

/// Kind 19 with proof_D out, kind 20 back: proof_M and the Mac ID checked, the host remembered.
#[allow(clippy::too_many_arguments)]
async fn exchange<S: AsyncReadExt + AsyncWriteExt + Unpin>(
    store: &Store,
    tls: &mut S,
    key: &[u8],
    method: &str,
    device_fp: [u8; 32],
    mac_fp: [u8; 32],
    host: &str,
    port: u16,
    name: &str,
    model: &str,
) -> Result<PairedMac, String> {
    let req = PairRequest {
        v: PairRequest::VERSION,
        method: method.into(),
        proof: base64url::encode(&proof::device_proof(key, &device_fp, &mac_fp)),
        name: name.into(),
        model: Some(model.into()),
        cable: None,
    };
    let msg = Message::new(Kind::PairRequest, sill_net::wall_clock(), false, encode(&req)).serialized();
    tls.write_all(&msg).await.map_err(|e| crate::tls::describe(&e))?;
    tls.flush().await.map_err(|e| e.to_string())?;
    let reply = read_one(tls, 15).await?;
    if reply.kind != Kind::PairResult {
        return Err(format!("the host answered kind {}, not a pairing result", reply.kind.as_u8()));
    }
    let r: PairResult = decode(&reply.payload).ok_or("the host's pairing result does not decode")?;
    if !r.ok {
        return Err(refusal_words(&r));
    }
    let proof_m = r.proof.as_deref().and_then(base64url::decode).ok_or("the host sent no proof")?;
    if !proof::is_valid_mac_proof(&proof_m, key, &mac_fp, &device_fp) {
        return Err("the host's proof does not check: not the computer that showed this code".into());
    }
    let mac_id = spki::mac_id(&mac_fp);
    if r.mac_id.as_deref() != Some(mac_id.as_str()) {
        return Err("the host's ID does not match its key".into());
    }
    let mut mac = PairedMac {
        fingerprint: base64url::encode(&mac_fp),
        mac_id,
        name: r.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| host.to_string()),
        recognition_key: r.recognition_key.clone(),
        addresses: Vec::new(),
        paired_at: sill_net::wall_clock(),
    };
    mac.answered_at(&format_address(host, port));
    macs::remember(store, mac.clone()).map_err(|e| format!("saving the pairing: {e}"))?;
    Ok(mac)
}

pub fn format_address(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

async fn read_one<S: AsyncReadExt + Unpin>(s: &mut S, secs: u64) -> Result<Message, String> {
    let mut reader = FrameReader::new(Limits::Device);
    let mut buf = vec![0u8; 16 * 1024];
    let deadline = std::time::Duration::from_secs(secs);
    tokio::time::timeout(deadline, async {
        loop {
            if let Some(m) = reader.next_message().map_err(|e| e.to_string())? {
                return Ok(m);
            }
            let n = s.read(&mut buf).await.map_err(|e| crate::tls::describe(&e))?;
            if n == 0 {
                return Err("the host closed the connection without an answer".to_string());
            }
            reader.push(&buf[..n]).map_err(|e| e.to_string())?;
        }
    })
    .await
    .map_err(|_| format!("no answer from the host in {secs} s"))?
}
