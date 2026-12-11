//! Only immutable declarations from one closed, detached submission. This is
//! deliberately NOT an asynchronous Host::submit, nor a read of guest bytes.
use super::{Deferred, Step, decl_plan};
use std::sync::{Arc, OnceLock, atomic::AtomicBool};

fn enabled() -> bool {
    const NAME: &str = "VICTORY_SUBMIT_LOOKAHEAD";
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick(NAME) {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os(NAME).is_some_and(|v| v == "1"))
}
pub(super) struct Hint {
    ticket: decl_plan::Ticket,
    index: usize,
    steps: usize,
}

pub(crate) fn offer(lists: &[crate::list::Detached]) {
    static SLOT: AtomicBool = AtomicBool::new(false);
    if !enabled() || lists.is_empty() || lists.len() > 64 {
        return;
    }
    let Some(slot) = decl_plan::reserve(&SLOT) else {
        return;
    };
    // Bound metadata scanned and retained as well as the number of batches.
    let steps: Vec<usize> = lists
        .iter()
        .map(|d| d.host().deferred().copies.len())
        .collect();
    let total = steps.iter().try_fold(0usize, |n, &m| n.checked_add(m));
    if !matches!(total, Some(128..=16_384)) {
        return;
    }

    let mut snapshots = Vec::with_capacity(lists.len());
    let mut records = 0;
    for list in lists {
        let mut writes = Vec::new();
        for (index, step) in list.host().deferred().copies.iter().enumerate() {
            if let Step::GpuWrite(shadow, start, len) = step {
                records += 1;
                if records > 8192 {
                    return;
                }
                writes.push((index, Arc::as_ptr(shadow) as usize, *start, *len));
            }
        }
        snapshots.push(writes);
    }
    let Some(ticket) = decl_plan::dispatch(slot, snapshots) else {
        return;
    };
    for (index, list) in lists.iter().enumerate() {
        list.host().deferred().write_hint = Some(Hint {
            ticket: ticket.clone(),
            index,
            steps: steps[index],
        });
    }
}

/// No waiting and no side effects on failure. The original synchronous scan
/// takes over if the helper was too slow, or these are not the sealed steps.
pub(super) fn checked(d: &Deferred) -> Option<&decl_plan::Plan> {
    let hint = d.write_hint.as_ref()?;
    if d.copies.len() != hint.steps {
        return None;
    }
    let plan = decl_plan::ready(&hint.ticket, hint.index)?;
    plan.iter()
        .all(|g| {
            matches!(d.copies.get(g.step),
        Some(Step::GpuWrite(s, ..)) if Arc::as_ptr(s) as usize == g.copy)
        })
        .then_some(plan)
}
