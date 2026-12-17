use super::*;
use crate::{ChatOperation, Destination, Provider};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

struct Fake {
    edits: bool,
    fail_post: AtomicBool,
    fail_edit: AtomicBool,
    wire: Mutex<Vec<(&'static str, String)>>,
}

impl Fake {
    fn new(edits: bool) -> Self {
        Self {
            edits,
            fail_post: false.into(),
            fail_edit: false.into(),
            wire: Mutex::default(),
        }
    }

    fn writes(&self, action: &str) -> usize {
        self.wire
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, _)| *op == action)
            .count()
    }

    fn record(&self, action: &'static str, data: &str) {
        self.wire.lock().unwrap().push((action, data.into()));
    }
}

impl Chat for Fake {
    fn respond<'a>(&'a self, _: &'a Message, text: &'a str) -> ChatOperation<'a, Receipt> {
        Box::pin(async move {
            self.record("reply", text);
            Ok(Receipt {
                message_id: "final".into(),
            })
        })
    }

    fn show_tool<'a>(
        &'a self,
        _: &'a Message,
        _: &'a str,
        _: ToolStatus,
        _: ToolPreview<'a>,
    ) -> ChatOperation<'a, Receipt> {
        Box::pin(std::future::ready(Err(Error::Unsupported)))
    }

    fn indicate_typing<'a>(&'a self, _: &'a Message) -> ChatOperation<'a, TypingOutcome> {
        Box::pin(std::future::ready(Ok(TypingOutcome::Unsupported)))
    }

    fn supports_tool_edits(&self) -> bool {
        self.edits
    }

    fn post_tool_page<'a>(
        &'a self,
        to: &'a Message,
        text: &'a FormattedText,
    ) -> ChatOperation<'a, PostedReply> {
        Box::pin(async move {
            self.record("post", text.body());
            if self.fail_post.load(Ordering::Relaxed) {
                return Err(Error::Transport);
            }
            Ok(PostedReply::new(
                to,
                Receipt {
                    message_id: "44".into(),
                },
            ))
        })
    }

    fn replace_tool_page<'a>(
        &'a self,
        to: &'a Message,
        posted: &'a PostedReply,
        text: &'a FormattedText,
    ) -> ChatOperation<'a, ()> {
        Box::pin(async move {
            posted.validate(to)?;
            assert_eq!(posted.message_id(), "44");
            self.record("edit", text.body());
            if self.fail_edit.load(Ordering::Relaxed) {
                return Err(Error::Transport);
            }
            Ok(())
        })
    }
}

fn incoming() -> Message {
    Message {
        provider: Provider::Telegram,
        event_id: "12".into(),
        sender_id: "88".into(),
        conversation_id: "-100".into(),
        thread_id: Some("8".into()),
        text: "go".into(),
        destination: Box::new(Destination::Telegram {
            bot: "10".into(),
            chat: -100,
            message: 12,
            topic: Some(8),
            attachment: None,
        }),
    }
}

#[tokio::test]
async fn repeated_call_updates_one_page_with_literal_command_and_no_output() {
    let connector = Fake::new(true);
    let message = incoming();
    let mut turn = Turn::new(&connector, &message, ToolDisplay::default());
    let start = || {
        let mut tool = ToolUpdate::new("shell-1", "exec_command", ToolStatus::Running);
        tool.command = Some("cargo check --locked\nprintf second line");
        tool.input = Some("INTERNAL_PARAM");
        tool.output = Some("PRIVATE_STDOUT");
        tool
    };
    turn.handle(AgentEvent::Tool(start())).await.unwrap();
    turn.handle(AgentEvent::Tool(start())).await.unwrap();
    assert_eq!(connector.writes("post"), 1);
    assert_eq!(connector.writes("edit"), 0);

    let mut done = ToolUpdate::new("shell-1", "exec_command", ToolStatus::Completed);
    done.exit_code = Some(1);
    turn.handle(AgentEvent::Tool(done)).await.unwrap();
    assert_eq!(connector.writes("edit"), 1);
    assert!(matches!(
        turn.handle(AgentEvent::Final("Conclusion")).await.unwrap(),
        TurnDelivery::Finished {
            reply: Some(_),
            activity_error: None
        }
    ));
    assert_eq!(connector.writes("reply"), 1);
    assert!(matches!(
        turn.handle(AgentEvent::Final("second")).await,
        Err(Error::TurnClosed)
    ));

    let wire = connector.wire.lock().unwrap();
    assert!(wire[1].1.contains("failed"));
    for (_, rendered) in &wire[..2] {
        assert!(rendered.contains("<code>cargo check --locked…</code>"));
        assert!(!rendered.contains("PRIVATE_STDOUT"));
        assert!(!rendered.contains("INTERNAL_PARAM"));
        assert!(!rendered.contains("printf"));
    }
}

#[tokio::test]
async fn no_edit_connector_flushes_one_page_at_end_with_only_selected_output() {
    let connector = Fake::new(false);
    let message = incoming();
    let mut turn = Turn::new(
        &connector,
        &message,
        ToolDisplay {
            commands: false,
            inputs: false,
            outputs: true,
        },
    );
    for id in ["first", "second"] {
        let mut update = ToolUpdate::new(id, "exec_command", ToolStatus::Running);
        update.repeat_group = Some("same");
        update.command = Some("ssh PRIVATE_HOST");
        update.input = Some("PRIVATE_ARGS");
        update.output = Some("approved_text *literal*");
        turn.handle(AgentEvent::Tool(update)).await.unwrap();
    }
    assert!(connector.wire.lock().unwrap().is_empty());
    assert!(matches!(
        turn.handle(AgentEvent::Interrupted).await.unwrap(),
        TurnDelivery::Finished {
            reply: None,
            activity_error: None
        }
    ));
    let wire = connector.wire.lock().unwrap();
    assert_eq!(wire.len(), 1);
    assert!(wire[0].1.contains("incomplete") && wire[0].1.contains("(2x)"));
    assert!(wire[0].1.contains("approved_text *literal*"));
    assert!(!wire[0].1.contains("PRIVATE_"));
}

#[tokio::test]
async fn uncertain_posts_and_failed_edits_never_create_another_notice() {
    let message = incoming();
    for fail_post in [true, false] {
        let connector = Fake::new(true);
        connector.fail_post.store(fail_post, Ordering::Relaxed);
        connector.fail_edit.store(!fail_post, Ordering::Relaxed);
        let mut turn = Turn::new(&connector, &message, ToolDisplay::default());
        let first = turn
            .handle(AgentEvent::Tool(ToolUpdate::new(
                "a",
                "read",
                ToolStatus::Running,
            )))
            .await;
        assert_eq!(first.is_err(), fail_post);
        let second = turn
            .handle(AgentEvent::Tool(ToolUpdate::new(
                "a",
                "read",
                ToolStatus::Completed,
            )))
            .await;
        assert_eq!(second.is_err(), !fail_post);
        turn.handle(AgentEvent::Tool(ToolUpdate::new(
            "b",
            "write",
            ToolStatus::Running,
        )))
        .await
        .unwrap();
        turn.handle(AgentEvent::Final("still one reply"))
            .await
            .unwrap();
        assert_eq!(connector.writes("post"), 1);
        assert_eq!(connector.writes("edit"), usize::from(!fail_post));
        assert_eq!(connector.writes("reply"), 1);
    }
}

#[test]
fn posted_reply_is_bound_to_private_installation_even_if_visible_ids_match() {
    let original = incoming();
    let mut other = incoming();
    let Destination::Telegram { bot, .. } = other.destination.as_mut() else {
        panic!("expected Telegram");
    };
    *bot = "20".into();
    let posted = PostedReply::new(
        &original,
        Receipt {
            message_id: "44".into(),
        },
    );
    assert_eq!(posted.validate(&original), Ok(()));
    assert_eq!(posted.validate(&other), Err(Error::WrongDestination));
}
