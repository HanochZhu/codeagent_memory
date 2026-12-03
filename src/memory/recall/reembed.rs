//! Re-embedding stored vectors after an embedding-model change.

use anyhow::Result;
use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::memory::embed::{cosine, encode_f32, Embedder};

/// Score and refresh only incompatible vectors discovered by the scoring pass.
/// `updated_at` stays put so a vector refresh is not treated as an edit.
pub(super) fn reembed_mismatched(
    conn: &Connection,
    embedder: &dyn Embedder,
    query_vec: &[f32],
    stale: &[String],
) -> Result<Vec<(String, f32)>> {
    if stale.is_empty() {
        return Ok(Vec::new());
    }
    let current = embedder.model_id();
    let mut scores = Vec::with_capacity(stale.len());
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    {
        let mut read = tx.prepare("SELECT summary, body FROM solutions WHERE id = ?1")?;
        let mut write =
            tx.prepare("UPDATE solutions SET embedding = ?1, embedding_model = ?2 WHERE id = ?3")?;
        for id in stale {
            let (summary, body): (String, String) =
                read.query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let embedding = embedder.embed(&format!("{summary}\n{body}"))?;
            scores.push((id.clone(), cosine(query_vec, &embedding)));
            write.execute(rusqlite::params![encode_f32(&embedding), current, id])?;
        }
    }
    tx.commit()?;
    let noun = if stale.len() == 1 {
        "memory"
    } else {
        "memories"
    };
    eprintln!("re-embedded {} {noun} with {current}", stale.len());
    Ok(scores)
}
