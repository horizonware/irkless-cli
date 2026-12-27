//! Repeat-rule calls (`add-cli-repeat-rules`).
//!
//! `PUT /api/tasks/{id}/recurrence` takes the full flat body of
//! `core::recurrence::request_body`; its reply is NOT read (instance dates
//! come back as PHP `DateTime` objects and no rule is included). The CLI
//! reads the template back with [`Client::get_task`] instead.
//! `DELETE …/recurrence?keepInstances=true` stops a series; 400/404 mean it
//! was already stopped and count as success. All of it is online-only.

use anyhow::{Context, Result};
use serde_json::Value;

use super::{Client, attachments::server_error_text, body};
use crate::models::Task;

/// What `PUT /tasks/{id}/recurrence` tells us we can use: the template id.
fn template_id_of(body: &str) -> Option<String> {
    serde_json::from_str::<Value>(body)
        .ok()?
        .get("templateId")?
        .as_str()
        .map(str::to_string)
}

fn send_error(action: &str, e: &reqwest::Error) -> anyhow::Error {
    anyhow::anyhow!("{action} failed: {e}")
}

impl Client {
    /// Set or replace the rule of `task_id` (the TEMPLATE id when editing).
    /// Returns the template's id.
    pub(crate) async fn put_recurrence(&self, task_id: &str, body: &Value) -> Result<String> {
        let url = format!("{}/tasks/{}/recurrence", self.base_url, task_id);
        let resp = self
            .authed_request_builder(reqwest::Method::PUT, &url)
            .await?
            .json(body)
            .send()
            .await
            .map_err(|e| send_error("Repeat", &e))?;
        let status = resp.status();
        if !status.is_success() {
            let text = body::read_short_text(resp).await.unwrap_or_default();
            return Err(anyhow::anyhow!(server_error_text("Repeat", status, &text)));
        }
        let text = body::read_text(resp)
            .await
            .context("Repeat saved but the reply could not be read")?;
        template_id_of(&text).context("Repeat saved but the reply named no template")
    }

    /// Stop the series, keeping its instances as ordinary tasks. An
    /// already-stopped series (400 / 404) is success.
    pub(crate) async fn delete_recurrence(&self, template_id: &str) -> Result<()> {
        let url = format!(
            "{}/tasks/{}/recurrence?keepInstances=true",
            self.base_url, template_id
        );
        let resp = self
            .authed_request_builder(reqwest::Method::DELETE, &url)
            .await?
            .send()
            .await
            .map_err(|e| send_error("Stop repeating", &e))?;
        let status = resp.status();
        if status.is_success() || matches!(status.as_u16(), 400 | 404) {
            return Ok(());
        }
        let text = body::read_short_text(resp).await.unwrap_or_default();
        Err(anyhow::anyhow!(server_error_text(
            "Stop repeating",
            status,
            &text
        )))
    }

    /// `GET /tasks/{id}`: one task row in the normal JSON shape.
    pub(crate) async fn get_task(&self, task_id: &str) -> Result<Task> {
        self.get_task_at(&format!("{}/tasks/{}", self.base_url, task_id))
            .await
    }

    /// `GET /tasks/{instance_id}/recurrence/template`: the template an
    /// instance belongs to.
    pub(crate) async fn get_template_of(&self, instance_id: &str) -> Result<Task> {
        self.get_task_at(&format!(
            "{}/tasks/{}/recurrence/template",
            self.base_url, instance_id
        ))
        .await
    }

    async fn get_task_at(&self, url: &str) -> Result<Task> {
        let resp = self
            .authed_request_builder(reqwest::Method::GET, url)
            .await?
            .send()
            .await
            .map_err(|e| send_error("Reading the task", &e))?;
        let status = resp.status();
        if !status.is_success() {
            let text = body::read_short_text(resp).await.unwrap_or_default();
            return Err(anyhow::anyhow!(server_error_text(
                "Reading the task",
                status,
                &text
            )));
        }
        let text = body::read_text(resp).await.unwrap_or_default();
        serde_json::from_str(&text).context("The server's task reply was unreadable")
    }
}

#[cfg(test)]
mod tests {
    use crate::api::test_server::{client_for, serve_once};

    use serde_json::json;

    #[tokio::test]
    async fn put_sends_the_full_body_and_returns_only_the_template_id() {
        // The real reply carries PHP DateTime objects in `instances`.
        let (base, server) = serve_once(
            "200 OK",
            r#"{"templateId":"tpl-1","instances":[{"id":"i1","dueDate":{"date":"2026-10-14 00:00:00.000000","timezone_type":3,"timezone":"UTC"}}]}"#,
        )
        .await;
        let (client, _tokens) = client_for(base);
        let body =
            json!({"repeatMode":"schedule","frequency":"weekly","interval":1,"daysOfWeek":[1,4]});

        let id = client.put_recurrence("t-1", &body).await.unwrap();

        assert_eq!(id, "tpl-1");
        let req = server.await.unwrap();
        assert!(req.starts_with("PUT /tasks/t-1/recurrence "), "{req}");
        assert!(req.contains(r#""daysOfWeek":[1,4]"#), "{req}");
        assert!(
            req.to_ascii_lowercase()
                .contains("authorization: bearer tok")
        );
    }

    #[tokio::test]
    async fn refusals_surface_the_servers_text() {
        let (base, server) = serve_once(
            "400 Bad Request",
            r#"{"error":"Instances cannot have their own recurrence"}"#,
        )
        .await;
        let (client, _tokens) = client_for(base);
        let err = client.put_recurrence("i", &json!({})).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "Instances cannot have their own recurrence"
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn delete_keeps_instances_and_treats_400_404_as_already_stopped() {
        let (base, server) = serve_once("200 OK", r#"{"success":true}"#).await;
        let (client, _tokens) = client_for(base);
        client.delete_recurrence("tpl-1").await.unwrap();
        let req = server.await.unwrap();
        assert!(
            req.starts_with("DELETE /tasks/tpl-1/recurrence?keepInstances=true "),
            "{req}"
        );

        for status in ["400 Bad Request", "404 Not Found"] {
            let (base, server) = serve_once(status, r#"{"error":"No recurrence"}"#).await;
            let (client, _tokens) = client_for(base);
            client.delete_recurrence("tpl-1").await.unwrap();
            server.await.unwrap();
        }

        let (base, server) = serve_once("500 Internal Server Error", r#"{"error":"boom"}"#).await;
        let (client, _tokens) = client_for(base);
        let err = client.delete_recurrence("tpl-1").await.unwrap_err();
        assert_eq!(err.to_string(), "boom");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn get_task_and_template_of_parse_a_template_row_with_its_rule() {
        let row = r#"{"id":"tpl-1","title":"Water plants","isTemplate":true,"dueDate":"2026-10-14T00:00:00+00:00","recurrence":{"repeatMode":"schedule","rruleString":"FREQ=WEEKLY;BYDAY=MO,TH","timezone":"Europe/London"}}"#;
        let (base, server) = serve_once("200 OK", row).await;
        let (client, _tokens) = client_for(base);
        let task = client.get_task("tpl-1").await.unwrap();
        assert!(task.is_template);
        assert_eq!(
            task.recurrence.as_ref().unwrap().rrule_string,
            "FREQ=WEEKLY;BYDAY=MO,TH"
        );
        assert!(server.await.unwrap().starts_with("GET /tasks/tpl-1 "));

        let (base, server) = serve_once("200 OK", row).await;
        let (client, _tokens) = client_for(base);
        client.get_template_of("inst-9").await.unwrap();
        assert!(
            server
                .await
                .unwrap()
                .starts_with("GET /tasks/inst-9/recurrence/template ")
        );
    }
}
