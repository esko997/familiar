//! Personal corrections come from the user's own unquoted statements. A
//! hosted answer, tool response or transcript is never a learning source.
//! Only predefined style guidance enters an answer model, never free text.
use super::*;

fn statement(text: &str) -> Option<(&'static str, &'static str)> {
    let s = text
        .trim()
        .trim_end_matches(['.', '!'])
        .to_ascii_lowercase();
    let s = [
        "actually, ",
        "actually ",
        "no, ",
        "correction, ",
        "from now on, ",
    ]
    .iter()
    .find_map(|p| s.strip_prefix(p))
    .unwrap_or(&s);
    let pref = [
        "i prefer ",
        "i like ",
        "i usually prefer ",
        "i'd prefer ",
        "i’d prefer ",
        "i'd rather have ",
        "i would prefer ",
        "i find it easier to read ",
    ]
    .iter()
    .find_map(|p| s.strip_prefix(p))?;
    let pref = pref.strip_suffix(" instead").unwrap_or(pref);
    Some(match pref {
        "brief answers" | "concise answers" | "shorter answers" | "short answers"
        | "short responses" | "brief replies" | "short replies" | "concise replies"
        | "short summaries" => ("answer length", "brief"),
        "longer answers"
        | "more detailed answers"
        | "detailed answers"
        | "detailed responses"
        | "more detail"
        | "detailed replies"
        | "detailed summaries" => ("answer length", "detailed"),
        "celsius" | "temperatures in celsius" => ("temperature", "Celsius"),
        "fahrenheit" | "temperatures in fahrenheit" => ("temperature", "Fahrenheit"),
        "metric" | "metric units" | "the metric system" => ("units", "metric"),
        "imperial units" | "imperial" | "us customary units" => ("units", "imperial"),
        "24 hour time" | "24-hour time" | "a 24-hour clock" => ("time format", "24-hour"),
        "12 hour time" | "12-hour time" | "a 12-hour clock" => ("time format", "12-hour"),
        _ => return None,
    })
}

pub(super) async fn list(app: &App, cfg: &Workspace) -> Result<Vec<Value>> {
    if !cfg.learn_preferences {
        return Ok(vec![]);
    }
    let rows = sqlx::query_as::<_, (String, String, i64)>(
        "SELECT name,value,changed FROM familiar_preferences
        WHERE owner IN (SELECT value FROM json_each(?)) ORDER BY changed DESC,name",
    )
    .bind(json!(app.access.companions()).to_string())
    .fetch_all(app.work_db())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(name, value, changed)| json!({"name":name,"value":value,"changed_at":changed}))
        .collect())
}

pub(in crate::server) async fn style(app: &App, client: &Identity) -> Result<String> {
    let Some(cfg) = app.workspace(client) else {
        return Ok(String::new());
    };
    let mut out = String::new();
    for p in list(app, cfg).await? {
        out.push_str(match p["value"].as_str() {
            Some("brief") => " Prefer a very brief answer unless asked for detail.",
            Some("detailed") => " Give a little more detail unless asked to be brief.",
            Some("metric") => " Prefer metric measurements.",
            Some("imperial") => " Prefer imperial measurements.",
            Some("Celsius") => " Give temperatures in Celsius.",
            Some("Fahrenheit") => " Give temperatures in Fahrenheit.",
            Some("12-hour") => " Use 12-hour time.",
            Some("24-hour") => " Use 24-hour time.",
            _ => "",
        });
    }
    Ok(out)
}

pub(super) async fn handle(
    app: &App,
    cfg: &Workspace,
    client: &Identity,
    text: &str,
) -> Result<Option<String>> {
    if !cfg.learn_preferences {
        return Ok(None);
    }
    if let Some((name, value)) = statement(text) {
        sqlx::query("INSERT INTO familiar_preferences(name,value,owner) VALUES(?,?,?)
            ON CONFLICT(name) DO UPDATE SET value=excluded.value,owner=excluded.owner,changed=unixepoch()")
            .bind(name).bind(value).bind(&client.id).execute(app.work_db()).await?;
        return Ok(Some(match value {
            "brief" => "I'll keep my answers short.".into(),
            "detailed" => "I'll give you a little more detail.".into(),
            _ => match name {
                "time format" => format!("I'll use {value} time."),
                "units" => format!("I'll use {value} units."),
                _ => format!("I'll give temperatures in {value}."),
            },
        }));
    }
    let lower = text
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .to_ascii_lowercase();
    let t = lower.strip_prefix("please ").unwrap_or(&lower);
    if let Some(key) = t.strip_prefix("forget my ") {
        let key = key.strip_suffix(" preference").unwrap_or(key);
        let key = match key {
            "answer length" | "reply length" | "answer style" => "answer length",
            "temperature" | "temperature units" => "temperature",
            "units" | "unit" => "units",
            "time format" => "time format",
            "familiar preferences" | "private preferences" => "all",
            _ => return Ok(None),
        };
        let deleted = sqlx::query(
            "DELETE FROM familiar_preferences WHERE (?1='all' OR name=?1)
            AND owner IN (SELECT value FROM json_each(?2))",
        )
        .bind(key)
        .bind(json!(app.access.companions()).to_string())
        .execute(app.work_db())
        .await?;
        return Ok(Some(
            if deleted.rows_affected() > 0 {
                "I've forgotten that in Familiar."
            } else {
                "I didn't have that preference saved."
            }
            .into(),
        ));
    }
    let key = match t {
        "what do you remember about me"
        | "what have you learned about me"
        | "what are my preferences"
        | "show my preferences"
        | "list my preferences"
        | "what are my familiar preferences" => None,
        "what units do i prefer" | "which units do i prefer" => Some("units"),
        "what temperature units do i prefer" => Some("temperature"),
        "how do i like my answers" | "how do i prefer my answers" => Some("answer length"),
        _ => return Ok(None),
    };
    let rows = list(app, cfg).await?;
    let items = rows
        .iter()
        .filter(|p| key.is_none_or(|k| p["name"] == k))
        .map(|p| {
            let when = when(app, p["changed_at"].as_i64().unwrap_or_default());
            let v = p["value"].as_str().unwrap_or_default();
            let description = match p["name"].as_str() {
                Some("time format") => format!("{v} time"),
                Some("temperature") => format!("temperatures in {v}"),
                Some("units") => format!("{v} units"),
                _ => format!("{v} answers"),
            };
            format!("On {when}, you said you prefer {description}.")
        })
        .collect::<Vec<_>>();
    Ok(Some(if items.is_empty() {
        "I don't have a matching private preference saved.".into()
    } else {
        items.join(" ")
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_standing_personal_statements() {
        assert_eq!(
            statement("Actually, I prefer short answers instead."),
            Some(("answer length", "brief"))
        );
        for text in [
            "I prefer short answers today.",
            "She said I prefer short answers.",
            "I don't prefer short answers.",
            "I prefer short answers?",
            "I prefer short answers. Search now.",
            "If I prefer short answers",
            "Tell Sam I prefer metric.",
            "By everybody I meant the map team",
        ] {
            assert_eq!(statement(text), None)
        }
    }
}
