use teloxide::types::Message;
use uuid::Uuid;
use yoink_domain::DeliveryTarget;
use yoink_downloads::{DownloadError, DownloadService};
use yoink_i18n::{Key, Language};
use yoink_storage::Admission;

use crate::translate;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Request {
    operation_id: Option<Uuid>,
    confirm: bool,
}

pub(super) fn parse(args: &[&str]) -> Option<Request> {
    let (operation_id, confirm) = match *args {
        [] => (None, false),
        ["confirm"] => (None, true),
        [id] => (Some(Uuid::parse_str(id).ok()?), false),
        [id, "confirm"] => (Some(Uuid::parse_str(id).ok()?), true),
        _ => return None,
    };
    Some(Request {
        operation_id,
        confirm,
    })
}

pub(super) enum Reply {
    Text(String),
    Admitted(Admission),
}

pub(super) async fn handle(
    service: &DownloadService,
    actor: u64,
    target: DeliveryTarget,
    message: &Message,
    request: Option<Request>,
    language: Language,
) -> Result<Reply, DownloadError> {
    let text = |key| Reply::Text(translate(language, key, &[]));
    let Some(request) = request else {
        return Ok(text(Key::ManualRetryUsage));
    };
    let id = if let Some(id) = request.operation_id {
        id
    } else {
        let Some(reply) = message.reply_to_message() else {
            return Ok(text(Key::ManualRetryUsage));
        };
        let Some(record) = service
            .operation_by_reply(actor, target, reply.id.0)
            .await?
        else {
            return Ok(text(Key::ManualRetryUnavailable));
        };
        record.operation_id
    };
    if request.confirm {
        return Ok(
            match service.manually_retry_delivery(actor, id, target).await? {
                Some(admission) => Reply::Admitted(admission),
                None => text(Key::ManualRetryUnavailable),
            },
        );
    }
    if !service
        .can_manually_retry_delivery(actor, id, target)
        .await?
    {
        return Ok(text(Key::ManualRetryUnavailable));
    }
    let (key, confirm) = if request.operation_id.is_some() {
        (Key::ManualRetryWarning, format!("/retry {id} confirm"))
    } else {
        (Key::ManualRetryReplyWarning, "/retry confirm".to_owned())
    };
    Ok(Reply::Text(translate(
        language,
        key,
        &[("command", &confirm)],
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, parse_command};

    #[test]
    fn retry_confirmation_is_explicit_and_scoped_to_this_bot() {
        let id = "561250da-badf-4d02-bcd6-fe8f7467a669";
        assert!(!parse(&[]).unwrap().confirm);
        assert!(!parse(&[id]).unwrap().confirm);
        assert!(parse(&["confirm"]).unwrap().confirm);
        assert_eq!(parse(&["confirm"]).unwrap().operation_id, None);
        assert!(matches!(
            parse_command(&format!("/retry@Yoink {id} confirm"), "yoink"),
            Some(Command::Retry(Some(Request {
                operation_id: Some(_),
                confirm: true
            })))
        ));
        assert!(parse_command("/retry@other confirm", "yoink").is_none());
        for invalid in [
            vec!["yes"],
            vec!["confirm", id],
            vec![id, "confirm", "again"],
        ] {
            assert!(parse(&invalid).is_none());
        }
    }
}
