//! The area cue colour is web-owned: a sync pull stores it, and a local area
//! write (reorder) keeps the stored cue — even when `App` holds a stale copy.

use super::handler_tests::harness;
use super::*;
use crate::core::commands::{AreaReorderPatch, reorder_area};

fn area(id: &str, order: &str, cue: Option<&str>) -> Area {
    Area {
        id: id.to_string(),
        name: id.to_string(),
        order: Some(order.to_string()),
        cue_color: cue.map(str::to_string),
        ..Default::default()
    }
}

fn stored_area(h: &StoreHandler, id: &str) -> Area {
    h.store
        .try_lock()
        .unwrap()
        .load_workspace()
        .unwrap()
        .areas
        .into_iter()
        .find(|a| a.id == id)
        .expect("area in store")
}

#[tokio::test]
async fn pulled_cue_survives_a_local_reorder_from_a_stale_app_copy() {
    let (h, mut app, _tmp, _rx) = harness();
    let pulled: Area = serde_json::from_value(serde_json::json!({
        "id": "a1", "name": "Financial", "order": "0|hz", "cueColor": "#0F766E"
    }))
    .unwrap();
    h.store
        .try_lock()
        .unwrap()
        .merge_snapshot(vec![pulled, area("a2", "0|i", None)])
        .unwrap();
    assert_eq!(stored_area(&h, "a1").cue_color.as_deref(), Some("#0F766E"));

    // `App` never saw the cue (e.g. the web set it after the last reload).
    app.data.areas = vec![area("a1", "0|hz", None), area("a2", "0|i", None)];
    let changes = reorder_area(
        &mut app.data.areas,
        "a1",
        AreaReorderPatch {
            order: "0|j".to_string(),
        },
    );
    let commit = Commit::new("Reorder area", app.data.full_workspace(), changes).reorder();
    let outcome = h.land_unmirrored(&app.mutation_context(), commit).await;
    assert!(!outcome.is_failure());

    let stored = stored_area(&h, "a1");
    assert_ne!(stored.order.as_deref(), Some("0|hz"), "reorder was written");
    assert_eq!(stored.cue_color.as_deref(), Some("#0F766E"));
}
