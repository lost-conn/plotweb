use std::sync::Arc;

#[derive(Clone)]
pub struct EmailService {
    client: reqwest::Client,
    api_key: String,
    from: String,
    app_url: String,
}

impl EmailService {
    /// Create an EmailService from environment variables.
    /// Returns None if RESEND_API_KEY is not set (notifications disabled).
    pub fn from_env() -> Option<Arc<Self>> {
        let api_key = std::env::var("RESEND_API_KEY").ok()?;
        if api_key.is_empty() {
            return None;
        }
        Some(Arc::new(Self {
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .connect_timeout(std::time::Duration::from_secs(5))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            api_key,
            from: std::env::var("RESEND_FROM")
                .unwrap_or_else(|_| "PlotWeb <notifications@plotweb.app>".into()),
            app_url: std::env::var("APP_URL")
                .unwrap_or_else(|_| "http://localhost:8080".into())
                .trim_end_matches('/')
                .to_string(),
        }))
    }

    async fn send_email(&self, to: &str, subject: &str, html: &str) {
        let res = self
            .client
            .post("https://api.resend.com/emails")
            .header("Authorization", format!("Bearer {}", self.api_key))
            .json(&serde_json::json!({
                "from": self.from,
                "to": [to],
                "subject": subject,
                "html": html,
            }))
            .send()
            .await;

        match res {
            Ok(resp) if !resp.status().is_success() => {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                eprintln!("Resend API error ({}): {}", status, body);
            }
            Err(e) => eprintln!("Failed to send email: {}", e),
            _ => {}
        }
    }

    /// Email a user a password-reset link. `token` is the raw (unhashed) token;
    /// the link points at the SPA reset page, which POSTs it back to redeem it.
    pub async fn send_password_reset(&self, to: &str, token: &str) {
        let subject = "Reset your PlotWeb password";
        let link = format!("{}/reset-password/{}", self.app_url, token);
        let html = format!(
            r#"<p>We received a request to reset your PlotWeb password.</p>
<p><a href="{link}">Choose a new password</a>. This link expires in 1 hour.</p>
<p>If you didn't request this, you can safely ignore this email — your password won't change.</p>"#
        );
        self.send_email(to, subject, &html).await;
    }

    /// Notify the book author that a reader left new feedback.
    pub async fn notify_new_feedback(
        &self,
        to: &str,
        book_title: &str,
        chapter_title: &str,
        reader_name: &str,
        comment: &str,
        book_id: &str,
    ) {
        let subject = format!("New feedback on \"{}\"", book_title);
        let link = project_link(&self.app_url, book_id);
        let html = format!(
            r#"<p><strong>{}</strong> left feedback on chapter "<strong>{}</strong>" in <em>{}</em>:</p>
<blockquote style="border-left: 3px solid #ccc; padding-left: 12px; color: #555;">{}</blockquote>
<p><a href="{link}">View in PlotWeb</a></p>"#,
            as_html(reader_name),
            as_html(chapter_title),
            as_html(book_title),
            as_html(comment),
        );
        self.send_email(to, &subject, &html).await;
    }

    /// Notify the book author that a reader replied to a feedback thread.
    pub async fn notify_reader_reply(
        &self,
        to: &str,
        book_title: &str,
        reader_name: &str,
        reply_content: &str,
        book_id: &str,
    ) {
        let subject = format!("{} replied to feedback on \"{}\"", reader_name, book_title);
        let link = project_link(&self.app_url, book_id);
        let html = format!(
            r#"<p><strong>{}</strong> replied to feedback on <em>{}</em>:</p>
<blockquote style="border-left: 3px solid #ccc; padding-left: 12px; color: #555;">{}</blockquote>
<p><a href="{link}">View in PlotWeb</a></p>"#,
            as_html(reader_name),
            as_html(book_title),
            as_html(reply_content),
        );
        self.send_email(to, &subject, &html).await;
    }

    /// Notify a beta reader that the author replied to their feedback.
    pub async fn notify_author_reply(
        &self,
        to: &str,
        book_title: &str,
        author_name: &str,
        reply_content: &str,
        token: &str,
    ) {
        let subject = format!("{} replied to your feedback on \"{}\"", author_name, book_title);
        let link = format!("{}/read/{}", self.app_url, token);
        let html = format!(
            r#"<p><strong>{}</strong> replied to your feedback on <em>{}</em>:</p>
<blockquote style="border-left: 3px solid #ccc; padding-left: 12px; color: #555;">{}</blockquote>
<p><a href="{link}">View in PlotWeb</a></p>"#,
            as_html(author_name),
            as_html(book_title),
            as_html(reply_content),
        );
        self.send_email(to, &subject, &html).await;
    }
}

/// The author's link to a project in the app (phase P, P6: `/project/{id}`; the old
/// `/book/{id}` still opens it, so links in emails already sent keep working).
fn project_link(app_url: &str, book_id: &str) -> String {
    format!("{app_url}/project/{book_id}")
}

/// What a person wrote, in the HTML of an email: as it was written, line breaks too.
fn as_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace("\r\n", "\n")
        .replace('\n', "<br>")
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_was_written_stays_text_and_keeps_its_lines() {
        assert_eq!(super::as_html("a\n\nb\r\nc"), "a<br><br>b<br>c");
        assert_eq!(super::as_html(r#"<a href="x">Q & A</a>"#), "&lt;a href=&quot;x&quot;&gt;Q &amp; A&lt;/a&gt;");
    }

    #[test]
    fn emails_link_to_the_project() {
        assert_eq!(
            super::project_link("https://pw.example", "b1"),
            "https://pw.example/project/b1"
        );
    }
}
