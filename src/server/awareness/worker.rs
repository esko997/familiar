//! The fast observer and the single, back-pressured summarizer have separate
//! tasks. Nothing waits for the summarizer on an interactive turn.
use super::*;
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};

pub(in crate::server) async fn start(app: &Shared) -> anyhow::Result<()> {
    let owner = std::sync::Arc::downgrade(app);
    // Keep expiring data even if the connector is later switched off.
    if app.awareness.is_none()
        && !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='work_focus')",
        )
        .fetch_one(app.work_db())
        .await?
    {
        return Ok(());
    }
    ledger::prune(app.work_db()).await?;
    let cleanup = owner.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(300)).await;
            let Some(app) = cleanup.upgrade() else { break };
            if ledger::prune(app.work_db()).await.is_err() {
                eprintln!("Could not prune Familiar workspace")
            }
        }
    });
    if app.awareness.is_none() {
        return Ok(());
    }
    let mut source = app
        .observer
        .as_ref()
        .expect("validated observer")
        .subscribe();
    let worker = owner.clone();
    tokio::spawn(async move {
        let mut refresh = Instant::now();
        loop {
            let Some(app) = owner.upgrade() else { break };
            let cfg = app.awareness.as_ref().unwrap();
            if !cfg.active() {
                break;
            }
            if let Some(fleet) = &cfg.reader
                && Instant::now() >= refresh
            {
                let ok = matches!(
                    timeout(Duration::from_secs(3), fleet.discover()).await,
                    Ok(Ok(_))
                );
                refresh = Instant::now() + Duration::from_secs(if ok { 45 } else { 6 });
            }
            if !cfg.active() {
                break;
            }
            if let Some(snapshot) = app.sessions() {
                let members = cfg.members();
                let mut unique = std::collections::HashSet::new();
                let agents = snapshot
                    .agents
                    .iter()
                    .filter(|a| {
                        members.contains(&a.host)
                            && !a.harness.is_empty()
                            && unique.insert(session_key(a))
                    })
                    .collect::<Vec<_>>();
                if ledger::observe(app.work_db(), &agents).await.is_err() {
                    eprintln!("Could not update Familiar activity")
                }
            }
            drop(app);
            if source.changed().await.is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        // Never honor ambient HTTP proxies for a private digest.
        let Ok(client) = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(2))
            .build()
        else {
            return;
        };
        let mut ticks = interval(Duration::from_secs(1));
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut model_retry = Instant::now();
        let mut store_retry = Instant::now();
        loop {
            ticks.tick().await;
            let Some(app) = worker.upgrade() else { break };
            let cfg = app.awareness.as_ref().unwrap();
            if !cfg.active() {
                break;
            }
            if interactive(&app) || store_retry > Instant::now() {
                continue;
            }
            // Back off the failing model only. Other agents can still supply
            // explicit updates during the cooldown.
            match process_one(&app, cfg, &client, model_retry <= Instant::now()).await {
                Ok(false) => {}
                Ok(true) => {
                    model_retry = Instant::now() + Duration::from_secs(30);
                }
                Err(_) => {
                    store_retry = Instant::now() + Duration::from_secs(15);
                    eprintln!("Familiar workspace update deferred");
                }
            }
        }
    });
    Ok(())
}

// A capture starts before transcription. Waiting for the chat semaphore
// alone would spend GPU time exactly as the user finishes speaking.
fn interactive(app: &App) -> bool {
    [&app.capture, &app.speech, &app.turns]
        .iter()
        .any(|slot| slot.available_permits() == 0)
}

async fn process_one(
    app: &App,
    cfg: &Workspace,
    client: &reqwest::Client,
    use_model: bool,
) -> Result<bool> {
    let Some(snapshot) = app.sessions() else {
        return Ok(false);
    };
    let replies = &app.actions.replies;
    let ready = ledger::ready(app.work_db(), cfg).await?;
    let Some((a, previous)) = ready.into_iter().find_map(|(key, old)| {
        snapshot
            .agents
            .iter()
            .find(|a| (cfg.reader.is_some() || replies.covers(&a.host)) && thread(a) == key)
            .map(|a| (a, old))
    }) else {
        return Ok(false);
    };
    let evidence = timeout(Duration::from_secs(5), async {
        match &cfg.reader {
            Some(fleet) => fleet.report(a).await,
            None => replies.report(a).await,
        }
    })
    .await;
    // A hold may have begun while SIDE2 was responding. In that case
    // leave this item due, so it is picked up again on the next idle tick.
    if !cfg.active() || interactive(app) {
        return Ok(false);
    }
    ledger::checked(app.work_db(), a).await?;
    let Ok(Ok(report)) = evidence else {
        return Ok(false);
    };
    let source = hash(json!(report));
    if previous.as_ref() == Some(&source) {
        return Ok(false);
    }
    let mut d = match &report {
        Some(text) => {
            digest::summarize(cfg.summarizer.as_ref().filter(|_| use_model), client, text).await
        }
        None => digest::Digest::default(),
    };
    let failed = d.degraded;
    d.degraded |= report.is_some() && cfg.summarizer.is_some() && !use_model;
    if cfg.active()
        && cfg.members().contains(&a.host)
        && app.sessions().is_some_and(|s| s.agents.contains(a))
    {
        ledger::record(app.work_db(), a, &source, d).await?;
    }
    Ok(failed)
}
