//! Agent2Agent: each named team agent is a local A2A server in front of ACP.
//! Shared `contextId` lets agents read peers via `tasks/list`.

use std::sync::{Arc, Mutex, OnceLock};

use a2a::*;
use a2a_client::agent_card::AgentCardResolver;
use a2a_client::A2AClientFactory;
use a2a_server::task_store::TaskVersion;
use a2a_server::{
    AgentExecutor, DefaultRequestHandler, ExecutorContext, InMemoryTaskStore, StaticAgentCard,
    TaskStore,
};
use futures::stream::{self, BoxStream, StreamExt};

/// Opening words of a team member's A2A ask - the capture drops it as OpenPrompt's own.
pub const A2A_ASK_HEAD: &str = "You are working over the Agent2Agent protocol as";

/// Loopback only: these endpoints drive real coding agents over your files.
const HOST: &str = "127.0.0.1";

/// One shared store so `tasks/list` on a run's `contextId` returns peers' work.
#[derive(Clone)]
struct SharedStore(Arc<InMemoryTaskStore>);

#[async_trait::async_trait]
impl TaskStore for SharedStore {
    async fn create(&self, task: Task) -> Result<TaskVersion, A2AError> {
        self.0.create(task).await
    }
    async fn update(&self, task: Task) -> Result<TaskVersion, A2AError> {
        self.0.update(task).await
    }
    async fn get(&self, task_id: &str) -> Result<Option<Task>, A2AError> {
        self.0.get(task_id).await
    }
    async fn list(&self, req: &ListTasksRequest) -> Result<ListTasksResponse, A2AError> {
        self.0.list(req).await
    }
}

fn store() -> SharedStore {
    static S: OnceLock<SharedStore> = OnceLock::new();
    S.get_or_init(|| SharedStore(Arc::new(InMemoryTaskStore::new())))
        .clone()
}

/// One team agent. Holds nothing about *where* the work runs — see [`assign`].
#[derive(Clone)]
pub struct Member {
    pub name: String,
    /// The role brief, used verbatim as the agent's system framing.
    pub persona: String,
    /// Set when the agent lives somewhere else entirely - we call it, not run it.
    pub remote_url: Option<String>,
}

/// What runs a local team agent's next turn. Failover is a map write. The
/// model is empty unless the agent definition (or automatic routing) named one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backing {
    pub backend: String,
    pub folder: String,
    pub model: String,
    /// Sub-task kind the pipeline classified this member as (`code`, `test`…).
    pub kind: String,
    /// Plan mode: the member may read and report, never edit.
    pub read_only: bool,
    /// Where the live view of this member's turn goes: `(project id, task id,
    /// step)`. None for a turn nobody is watching (tests, remote callers).
    pub live: Option<(String, serde_json::Value, u64)>,
}

static ASSIGN: Mutex<Option<std::collections::HashMap<String, Backing>>> = Mutex::new(None);

/// Stream this member's next turn to the chat as `step` of the task.
#[allow(dead_code)]
pub fn watch(name: &str, project_id: &str, task_id: &serde_json::Value, step: u64) {
    let mut g = ASSIGN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(b) = g.as_mut().and_then(|m| m.get_mut(name)) {
        b.live = Some((project_id.to_string(), task_id.clone(), step));
    }
}

/// Point one agent at the CLI that should run its next turn, on `model` when
/// its definition names one rather than the CLI's own binding.
#[cfg(test)]
pub fn assign(name: &str, backend: &str, folder: &str, model: Option<&str>) {
    assign_with(name, backend, folder, model, "code", false);
}

/// Point one agent at the CLI that should run its next turn: on `model` when
/// its definition (or Automatic) names one, as work of `kind`, and read-only
/// for a Plan-mode run.
#[allow(dead_code)]
pub fn assign_with(
    name: &str,
    backend: &str,
    folder: &str,
    model: Option<&str>,
    kind: &str,
    read_only: bool,
) {
    let mut g = ASSIGN.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(Default::default).insert(
        name.to_string(),
        Backing {
            backend: backend.to_string(),
            folder: folder.to_string(),
            model: model.unwrap_or("").to_string(),
            kind: kind.to_string(),
            read_only,
            live: None,
        },
    );
}

fn backing(name: &str) -> Option<Backing> {
    ASSIGN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()?
        .get(name)
        .cloned()
}

/// URL-safe id for a member, used as its endpoint path and card name.
pub fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') {
            s.push('-'); // one separator per run, so "C++ Dev" is `c-dev`
        }
    }
    let s = s.trim_matches('-');
    if s.is_empty() {
        "agent".into()
    } else {
        s.to_string()
    }
}

// ---- the executor: an A2A agent backed by one of our CLIs ----

struct TeamExecutor(Member);

impl TeamExecutor {
    /// The prompt a member gets: its own brief, whatever the caller sent, and
    /// whatever its peers have already filed under this `contextId`.
    fn ask(&self, text: &str, peers: &str) -> String {
        // Persona is already in `text` (the pipeline brief). Repeating it here
        // doubled the prompt and pushed hosted turns past AppSync's 30s cap.
        format!(
            "{A2A_ASK_HEAD} \"{}\". Do only the part \
             your role covers, and stay out of the areas the other agents own so your work \
             does not collide with theirs. Reply with a concrete, self-contained account of \
             what you changed - your peers read it verbatim.\n\n{peers}{text}",
            self.0.name,
        )
    }
}

/// Peers' finished work on this context. Empty if this member started first.
fn peer_digest(context_id: &str, me: &TaskId) -> String {
    let done: Vec<String> = context_tasks_inner(context_id)
        .into_iter()
        .filter(|(id, state, text)| {
            id != me && *state == TaskState::Completed && !text.trim().is_empty()
        })
        .map(|(_, _, text)| text)
        .collect();
    if done.is_empty() {
        return String::new();
    }
    format!(
        "## Already done by other agents on this task (A2A context {context_id})\n{}\n\n\
         Build on this instead of redoing it.\n\n",
        done.join("\n\n---\n\n")
    )
}

fn text_of(message: &Option<Message>) -> String {
    message
        .as_ref()
        .map(|m| {
            m.parts
                .iter()
                .filter_map(|p| match &p.content {
                    PartContent::Text(t) => Some(t.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn status_event(task_id: &TaskId, context_id: &str, state: TaskState) -> StreamResponse {
    StreamResponse::StatusUpdate(TaskStatusUpdateEvent {
        task_id: task_id.clone(),
        context_id: context_id.to_string(),
        status: TaskStatus {
            state,
            message: None,
            timestamp: Some(chrono::Utc::now()),
        },
        metadata: None,
    })
}

fn done_event(
    task_id: TaskId,
    context_id: String,
    state: TaskState,
    text: String,
) -> StreamResponse {
    StreamResponse::Task(Task {
        id: task_id.clone(),
        context_id: context_id.clone(),
        status: TaskStatus {
            state,
            message: Some(Message {
                role: Role::Agent,
                message_id: new_message_id(),
                task_id: Some(task_id),
                context_id: Some(context_id),
                parts: vec![Part::text(text)],
                metadata: None,
                extensions: None,
                reference_task_ids: None,
            }),
            timestamp: Some(chrono::Utc::now()),
        },
        artifacts: None,
        history: None,
        metadata: None,
    })
}

#[async_trait::async_trait]
impl AgentExecutor for TeamExecutor {
    fn execute(
        &self,
        ctx: ExecutorContext,
    ) -> BoxStream<'static, Result<StreamResponse, A2AError>> {
        let (task_id, context_id) = ctx.task_info();
        let ask = self.ask(&text_of(&ctx.message), &peer_digest(&context_id, &task_id));
        let working = status_event(&task_id, &context_id, TaskState::Working);
        let Some(Backing {
            backend,
            folder,
            model,
            kind,
            read_only,
            live,
        }) = backing(&self.0.name)
        else {
            let name = self.0.name.clone();
            return Box::pin(stream::once(async move {
                Ok(done_event(
                    task_id,
                    context_id,
                    TaskState::Failed,
                    format!("No agent is connected to run {name}."),
                ))
            }));
        };
        let finished = async move {
            // The ACP call is blocking and can run for minutes - off the reactor.
            let out = tokio::task::spawn_blocking(move || {
                // The live view is per thread; this is the thread the CLI runs on.
                if let Some((project_id, task_id, step)) = &live {
                    crate::live::begin(project_id, task_id, *step, &backend);
                }
                let out = if read_only {
                    crate::acp::prompt_agent_task_readonly(
                        &backend,
                        &folder,
                        &ask,
                        &kind,
                        Some(&model),
                    )
                } else {
                    crate::acp::prompt_agent_task_on(&backend, &folder, &ask, &kind, Some(&model))
                };
                crate::live::end();
                out
            })
            .await
            .map_err(|e| A2AError::internal(format!("agent panicked: {e}")));
            Ok(match out {
                Ok(Ok(o)) => done_event(task_id, context_id, TaskState::Completed, o.text),
                Ok(Err(e)) if crate::acp::is_cancel(&e) => {
                    done_event(task_id, context_id, TaskState::Canceled, e)
                }
                Ok(Err(e)) => done_event(task_id, context_id, TaskState::Failed, e),
                Err(e) => done_event(task_id, context_id, TaskState::Failed, e.to_string()),
            })
        };
        Box::pin(stream::once(async move { Ok(working) }).chain(stream::once(finished)))
    }

    fn cancel(&self, ctx: ExecutorContext) -> BoxStream<'static, Result<StreamResponse, A2AError>> {
        // Stop is global in this app: one signal aborts every in-flight agent.
        crate::acp::abort_now();
        let (task_id, context_id) = ctx.task_info();
        Box::pin(stream::once(async move {
            Ok(status_event(&task_id, &context_id, TaskState::Canceled))
        }))
    }
}

// ---- the server ----

struct Running {
    port: u16,
    /// Roster fingerprint - the router is static, so a changed roster restarts it.
    key: String,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
}

static SERVER: Mutex<Option<Running>> = Mutex::new(None);

fn card_for(m: &Member, base: &str) -> AgentCard {
    let slug = slug(&m.name);
    AgentCard {
        name: m.name.clone(),
        description: m.persona.clone(),
        version: a2a::VERSION.to_string(),
        provider: Some(AgentProvider {
            organization: "OpenPrompt".to_string(),
            url: "https://github.com/openprompt".to_string(),
        }),
        capabilities: AgentCapabilities {
            streaming: Some(true),
            push_notifications: Some(false),
            extensions: None,
            extended_agent_card: None,
        },
        skills: vec![AgentSkill {
            id: slug.clone(),
            name: m.name.clone(),
            description: m.persona.clone(),
            tags: vec!["coding".to_string()],
            examples: None,
            input_modes: None,
            output_modes: None,
            security_requirements: None,
        }],
        default_input_modes: vec!["text/plain".to_string()],
        default_output_modes: vec!["text/plain".to_string()],
        supported_interfaces: vec![AgentInterface::new(
            format!("{base}/agents/{slug}/jsonrpc"),
            TRANSPORT_PROTOCOL_JSONRPC,
        )],
        security_schemes: None,
        security_requirements: None,
        documentation_url: None,
        icon_url: None,
        signatures: None,
    }
}

/// Fingerprint of what the router would serve; a change means a rebuild.
fn roster_key(members: &[Member]) -> String {
    members
        .iter()
        .map(|m| format!("{}|{}", m.name, m.persona))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Start (or restart) the local A2A server for `members`; returns its base URL.
/// Remote members are skipped - they are already served somewhere else.
pub fn serve(members: &[Member]) -> Result<String, String> {
    let local: Vec<Member> = members
        .iter()
        .filter(|m| m.remote_url.is_none())
        .cloned()
        .collect();
    let key = roster_key(&local);
    {
        let cur = SERVER.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = cur.as_ref() {
            if r.key == key {
                return Ok(format!("http://{HOST}:{}", r.port));
            }
        }
    }
    // Roster changed: drop the old router before binding a new one.
    if let Some(mut old) = SERVER.lock().unwrap_or_else(|e| e.into_inner()).take() {
        if let Some(tx) = old.shutdown.take() {
            let _ = tx.send(());
        }
    }

    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<u16, String>>();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let members = local.clone();
    tauri::async_runtime::spawn(async move {
        let listener = match tokio::net::TcpListener::bind((HOST, 0)).await {
            Ok(l) => l,
            Err(e) => {
                let _ = ready_tx.send(Err(format!("Couldn't start the A2A server: {e}")));
                return;
            }
        };
        let port = match listener.local_addr() {
            Ok(a) => a.port(),
            Err(e) => {
                let _ = ready_tx.send(Err(e.to_string()));
                return;
            }
        };
        let base = format!("http://{HOST}:{port}");
        let mut app = axum::Router::new();
        for m in &members {
            let handler = Arc::new(DefaultRequestHandler::new(TeamExecutor(m.clone()), store()));
            let card = Arc::new(StaticAgentCard::new(card_for(m, &base)));
            let one = axum::Router::new()
                .nest("/jsonrpc", a2a_server::jsonrpc::jsonrpc_router(handler))
                .merge(a2a_server::agent_card::agent_card_router(card));
            app = app.nest(&format!("/agents/{}", slug(&m.name)), one);
        }
        let _ = ready_tx.send(Ok(port));
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stop_rx.await;
            })
            .await;
    });

    let port = ready_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .map_err(|_| "The A2A server didn't start.".to_string())??;
    *SERVER.lock().unwrap_or_else(|e| e.into_inner()) = Some(Running {
        port,
        key,
        shutdown: Some(stop_tx),
    });
    Ok(format!("http://{HOST}:{port}"))
}

/// Where a member's agent card lives - ours locally, or wherever it really is.
pub fn card_url(m: &Member, base: &str) -> String {
    match &m.remote_url {
        Some(u) => u.trim_end_matches('/').to_string(),
        None => format!("{base}/agents/{}", slug(&m.name)),
    }
}

// ---- the client ----

/// Send one message to `agent_url` inside `context_id`; returns its reply.
/// Blocking: the pipeline drives it from its own thread.
#[allow(dead_code)]
pub fn send(agent_url: &str, context_id: &str, text: &str) -> Result<String, String> {
    let url = agent_url.to_string();
    let context_id = context_id.to_string();
    let text = text.to_string();
    tauri::async_runtime::block_on(async move {
        let card = AgentCardResolver::new(None)
            .resolve(&url)
            .await
            .map_err(|e| format!("No A2A agent card at {url}: {e}"))?;
        let client = A2AClientFactory::builder()
            .preferred_bindings(vec![TRANSPORT_PROTOCOL_JSONRPC.to_string()])
            .build()
            .create_from_card(&card)
            .await
            .map_err(|e| format!("Couldn't connect to {}: {e}", card.name))?;
        let mut message = Message::new(Role::User, vec![Part::text(text)]);
        // One contextId per run is what makes this a shared conversation.
        message.context_id = Some(context_id);
        let req = SendMessageRequest {
            message,
            configuration: None,
            metadata: None,
            tenant: None,
        };
        match client.send_message(&req).await {
            Ok(SendMessageResponse::Task(t)) => reply_of(&t),
            Ok(SendMessageResponse::Message(m)) => Ok(text_of(&Some(m))),
            Err(e) => Err(e.to_string()),
        }
    })
}

/// The agent's answer, or its failure, out of a finished task.
#[allow(dead_code)]
fn reply_of(t: &Task) -> Result<String, String> {
    let said = text_of(&t.status.message);
    match t.status.state {
        TaskState::Completed => {
            if said.trim().is_empty() {
                Err("The agent returned nothing.".into())
            } else {
                Ok(said)
            }
        }
        TaskState::Canceled => Err(crate::acp::CANCELLED.to_string()),
        _ => Err(if said.trim().is_empty() {
            "The agent failed.".into()
        } else {
            said
        }),
    }
}

/// Every task filed under `context_id`, as (id, state, reply).
fn context_tasks_inner(context_id: &str) -> Vec<(TaskId, TaskState, String)> {
    let req = ListTasksRequest {
        context_id: Some(context_id.to_string()),
        status: None,
        page_size: Some(50),
        page_token: None,
        history_length: None,
        status_timestamp_after: None,
        include_artifacts: None,
        tenant: None,
    };
    // Already on the Tauri runtime — don't block it; futures drives the store locks.
    futures::executor::block_on(async move {
        match store().list(&req).await {
            Ok(r) => r
                .tasks
                .iter()
                .map(|t| {
                    (
                        t.id.clone(),
                        t.status.state.clone(),
                        text_of(&t.status.message),
                    )
                })
                .collect(),
            Err(_) => Vec::new(),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    /// A member's ask lands in its CLI's transcript; capture must not keep it.
    #[test]
    fn member_ask_is_not_captured() {
        let member = TeamExecutor(Member {
            name: "QA".into(),
            persona: "You test the API.".into(),
            remote_url: None,
        });
        let ask = member.ask("check the login form", "");
        let line = json!({ "type": "user", "message": { "content": ask } });
        assert!(crate::capture::parse::extract_prompt("claude", &line).is_none());
    }

    #[test]
    fn slugs_are_url_safe_and_never_empty() {
        assert_eq!(slug("Frontend Developer"), "frontend-developer");
        assert_eq!(slug("QA"), "qa");
        assert_eq!(slug("  !!!  "), "agent");
        assert_eq!(slug("C++ Dev"), "c-dev");
    }

    #[test]
    fn a_remote_member_keeps_its_own_url() {
        let mut m = Member {
            name: "Reviewer".into(),
            persona: "You review".into(),
            remote_url: None,
        };
        assert_eq!(
            card_url(&m, "http://127.0.0.1:9"),
            "http://127.0.0.1:9/agents/reviewer"
        );
        m.remote_url = Some("https://example.com/agent/".into());
        assert_eq!(
            card_url(&m, "http://127.0.0.1:9"),
            "https://example.com/agent"
        );
    }

    /// The whole point: the agents are really reachable. Start the server and
    /// fetch one agent card back over HTTP, card route and nesting included.
    #[test]
    fn agents_are_served_and_discoverable() {
        let members = vec![
            Member {
                name: "Frontend Developer".into(),
                persona: "You own the UI.".into(),
                remote_url: None,
            },
            Member {
                name: "QA".into(),
                persona: "You test.".into(),
                remote_url: None,
            },
            // a remote member is not ours to serve
            Member {
                name: "Remote".into(),
                persona: "elsewhere".into(),
                remote_url: Some("https://example.com/a".into()),
            },
        ];
        let base = serve(&members).expect("server starts");
        assert!(base.starts_with("http://127.0.0.1:"), "{base}");

        let url = format!(
            "{}/.well-known/agent-card.json",
            card_url(&members[0], &base)
        );
        let body = ureq::get(&url)
            .call()
            .expect("card fetch")
            .body_mut()
            .read_to_string()
            .unwrap();
        let card: Value = serde_json::from_str(&body).expect("card is JSON");
        assert_eq!(card["name"], "Frontend Developer");
        assert_eq!(card["skills"][0]["id"], "frontend-developer");
        assert_eq!(
            card["supportedInterfaces"][0]["url"],
            json!(format!("{base}/agents/frontend-developer/jsonrpc"))
        );

        // the second member is served too, and the remote one is not
        let qa = format!(
            "{}/.well-known/agent-card.json",
            card_url(&members[1], &base)
        );
        assert!(ureq::get(&qa).call().is_ok(), "QA must be served at {qa}");
        let ghost = format!("{base}/agents/remote/.well-known/agent-card.json");
        assert!(
            ureq::get(&ghost).call().is_err(),
            "a remote agent is not ours to serve"
        );

        // same roster, same server - no restart, no new port
        assert_eq!(serve(&members).unwrap(), base);
    }

    /// A changed roster must restart the router; a changed *backend* must not,
    /// or every quota failover would tear the server down mid-run.
    #[test]
    fn roster_key_tracks_identity_not_backend() {
        let m = |n: &str, p: &str| Member {
            name: n.into(),
            persona: p.into(),
            remote_url: None,
        };
        let a = vec![m("A", "p")];
        assert_eq!(roster_key(&a), roster_key(&vec![m("A", "p")]));
        assert_ne!(roster_key(&a), roster_key(&vec![m("A", "different brief")]));
        assert_ne!(roster_key(&a), roster_key(&vec![m("B", "p")]));
        assert_ne!(roster_key(&a), roster_key(&vec![m("A", "p"), m("B", "p")]));

        // the backend lives in ASSIGN, entirely outside the fingerprint
        assign("A", "claude", "/tmp", None);
        let b = backing("A").unwrap();
        assert_eq!((b.backend.as_str(), b.model.as_str()), ("claude", ""));
        assign("A", "cursor", "/tmp", None);
        assert_eq!(backing("A").unwrap().backend, "cursor");
        // …and so does the agent's own model, which failover must not drop.
        assign("A", "cursor", "/tmp", Some("opus"));
        assert_eq!(backing("A").unwrap().model, "opus");
        // the work kind and read-only flag ride along for Plan-mode team runs
        assign_with("A", "cursor", "/tmp", None, "test", true);
        let b = backing("A").unwrap();
        assert!(b.read_only && b.kind == "test");
        assert_eq!(roster_key(&a), roster_key(&vec![m("A", "p")]));
    }
}
