use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Attachment, Mailbox, MultiPart, SinglePart, header::ContentType},
    transport::smtp::authentication::Credentials,
};
use thiserror::Error;
use tokio::sync::Mutex;

use crate::config::Config;

const EMAIL_LOGO_BYTES: &[u8] = include_bytes!("../assets/newtonbotics-logo.jpg");

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct EmailMessage {
    pub from: Option<String>,
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: String,
}

#[derive(Debug, Error)]
#[error("{0}")]
pub struct MailerError(pub String);

#[async_trait]
pub trait Mailer: Send + Sync {
    async fn send(&self, message: EmailMessage) -> Result<(), MailerError>;
}

#[derive(Clone, Default)]
pub struct RecordingMailer {
    messages: Arc<Mutex<Vec<EmailMessage>>>,
    fail_sends: bool,
}

impl RecordingMailer {
    /// A recorder whose every send fails, for exercising delivery-failure paths.
    pub fn failing() -> Self {
        Self {
            fail_sends: true,
            ..Self::default()
        }
    }

    pub async fn messages(&self) -> Vec<EmailMessage> {
        self.messages.lock().await.clone()
    }
}

#[async_trait]
impl Mailer for RecordingMailer {
    async fn send(&self, message: EmailMessage) -> Result<(), MailerError> {
        if self.fail_sends {
            return Err(MailerError("simulated SMTP outage".into()));
        }
        self.messages.lock().await.push(message);
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
pub struct ConsoleMailer;

#[async_trait]
impl Mailer for ConsoleMailer {
    async fn send(&self, message: EmailMessage) -> Result<(), MailerError> {
        println!(
            "\n--- Development email ---\nTo: {}\nSubject: {}\n{}\n-------------------------",
            message.to, message.subject, message.text
        );
        Ok(())
    }
}

pub struct SmtpMailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl SmtpMailer {
    pub fn from_config(config: &Config) -> Result<Self, MailerError> {
        if config.smtp_user.is_empty() || config.smtp_pass.is_empty() {
            return Err(MailerError(
                "SMTP_USER and SMTP_PASS are required for SMTP delivery".into(),
            ));
        }
        let from_value = if config.smtp_from.is_empty() {
            config.smtp_user.as_str()
        } else {
            config.smtp_from.as_str()
        };
        let from = from_value
            .parse::<Mailbox>()
            .map_err(|error| MailerError(format!("SMTP_FROM is invalid: {error}")))?;
        let credentials = Credentials::new(config.smtp_user.clone(), config.smtp_pass.clone());
        let builder = if config.smtp_port == 587 {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&config.smtp_host)
        } else {
            AsyncSmtpTransport::<Tokio1Executor>::relay(&config.smtp_host)
        }
        .map_err(|error| MailerError(format!("SMTP host is invalid: {error}")))?;
        let transport = builder
            .port(config.smtp_port)
            .credentials(credentials)
            .build();
        Ok(Self { transport, from })
    }
}

#[async_trait]
impl Mailer for SmtpMailer {
    async fn send(&self, message: EmailMessage) -> Result<(), MailerError> {
        let from = match message.from.as_deref().filter(|v| !v.is_empty()) {
            Some(raw) => raw
                .parse::<Mailbox>()
                .map_err(|error| MailerError(format!("sender address is invalid: {error}")))?,
            None => self.from.clone(),
        };
        let to = message
            .to
            .parse::<Mailbox>()
            .map_err(|error| MailerError(format!("recipient address is invalid: {error}")))?;
        let has_inline_logo = message.html.contains("cid:newtonbotics-logo.jpg");
        let body = if has_inline_logo {
            let content_type = ContentType::parse("image/jpeg")
                .map_err(|error| MailerError(format!("logo content type invalid: {error}")))?;
            let inline_logo = Attachment::new_inline("newtonbotics-logo.jpg".into())
                .body(EMAIL_LOGO_BYTES.to_vec(), content_type);
            MultiPart::alternative()
                .singlepart(SinglePart::plain(message.text))
                .multipart(
                    MultiPart::related()
                        .singlepart(SinglePart::html(message.html))
                        .singlepart(inline_logo),
                )
        } else {
            MultiPart::alternative_plain_html(message.text, message.html)
        };
        let email = Message::builder()
            .from(from)
            .to(to)
            .subject(message.subject)
            .multipart(body)
            .map_err(|error| MailerError(format!("email could not be built: {error}")))?;
        self.transport
            .send(email)
            .await
            .map_err(|error| MailerError(format!("SMTP delivery failed: {error}")))?;
        Ok(())
    }
}

pub struct BrevoMailer {
    http: reqwest::Client,
    api_key: String,
    from_name: String,
    from_email: String,
}

impl BrevoMailer {
    pub fn from_config(config: &Config) -> Result<Self, MailerError> {
        if config.brevo_api_key.is_empty() {
            return Err(MailerError(
                "BREVO_API_KEY is required for Brevo delivery".into(),
            ));
        }
        let raw_from = if !config.smtp_from.is_empty() {
            config.smtp_from.as_str()
        } else if !config.smtp_user.is_empty() {
            config.smtp_user.as_str()
        } else {
            return Err(MailerError(
                "SMTP_FROM is required when using BREVO_API_KEY".into(),
            ));
        };
        let mailbox = raw_from
            .parse::<Mailbox>()
            .map_err(|error| MailerError(format!("SMTP_FROM is invalid: {error}")))?;
        Ok(Self {
            http: reqwest::Client::new(),
            api_key: config.brevo_api_key.clone(),
            from_name: mailbox
                .name
                .unwrap_or_else(|| "NewtonBotics Lab".to_owned()),
            from_email: mailbox.email.to_string(),
        })
    }
}

#[async_trait]
impl Mailer for BrevoMailer {
    async fn send(&self, message: EmailMessage) -> Result<(), MailerError> {
        let (from_name, from_email) = match message.from.as_deref().filter(|v| !v.is_empty()) {
            Some(raw) => {
                let mailbox = raw
                    .parse::<Mailbox>()
                    .map_err(|error| MailerError(format!("sender address is invalid: {error}")))?;
                (
                    mailbox.name.unwrap_or_else(|| self.from_name.clone()),
                    mailbox.email.to_string(),
                )
            }
            None => (self.from_name.clone(), self.from_email.clone()),
        };
        let to = message
            .to
            .parse::<Mailbox>()
            .map_err(|error| MailerError(format!("recipient address is invalid: {error}")))?;
        let mut payload = serde_json::json!({
            "sender": {
                "name": from_name,
                "email": from_email,
            },
            "to": [{ "email": to.email.to_string() }],
            "subject": message.subject,
            "textContent": message.text,
            "htmlContent": message.html,
        });
        if payload["htmlContent"]
            .as_str()
            .is_some_and(|html| html.contains("cid:newtonbotics-logo.jpg"))
        {
            payload["attachment"] = serde_json::json!([{
                "content": base64::engine::general_purpose::STANDARD.encode(EMAIL_LOGO_BYTES),
                "name": "newtonbotics-logo.jpg",
            }]);
        }
        let response = self
            .http
            .post("https://api.brevo.com/v3/smtp/email")
            .header("api-key", &self.api_key)
            .json(&payload)
            .send()
            .await
            .map_err(|error| MailerError(format!("Brevo delivery failed: {error}")))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(MailerError(format!("Brevo returned {status}: {body}")));
        }
        Ok(())
    }
}

pub fn create_mailer(config: &Config) -> Result<Arc<dyn Mailer>, MailerError> {
    if !config.brevo_api_key.is_empty() {
        Ok(Arc::new(BrevoMailer::from_config(config)?))
    } else if config.app_env == "development" && config.smtp_pass.is_empty() {
        Ok(Arc::new(ConsoleMailer))
    } else {
        Ok(Arc::new(SmtpMailer::from_config(config)?))
    }
}
