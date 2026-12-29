//! Owns one RunInference request and cancels its provider work when the request ends.
use std::collections::{HashMap, HashSet};

use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::{
    cursor::{
        protocol::proto::run_inference::v1::{
            self as ri, run_inference_client_message::Message as Client,
            run_inference_server_message::Message as Server,
        },
        TransportRegistry,
    },
    model::{ModelInvocation, ModelSpec, ToolCallContent},
    provider::{FinishReason, ModelEvent, ProviderStream},
    Error, Result,
};

use super::{compaction::Compaction, encoding, request, response};

#[allow(clippy::large_enum_variant)]
pub(crate) enum RunEvent {
    Message(String, ri::RunInferenceServerMessage),
    End(String, RunStatus),
}

pub(crate) struct RunInput {
    pub seq: u64,
    pub message: Client,
}

pub(crate) struct RunStatus {
    pub code: i32,
    pub message: &'static str,
}

impl RunStatus {
    const OK: Self = Self {
        code: 0,
        message: "",
    };
    const CANCELLED: Self = Self {
        code: 1,
        message: "本次运行已取消。",
    };
    const NO_LICENSE: Self = Self {
        code: 16,
        message: "请在 Cursor Way 登录后重试。",
    };

    fn invalid(message: &'static str) -> Self {
        Self { code: 3, message }
    }
}

pub(crate) async fn serve_run(
    registry: TransportRegistry,
    identity: ri::AgentWebSocketRunIdentity,
    mut input: mpsc::Receiver<RunInput>,
    output: mpsc::Sender<RunEvent>,
    cancelled: CancellationToken,
) {
    let mut run = Run {
        registry,
        identity,
        output: &output,
        selection: None,
        conversation: None,
        invocation_count: 0,
        seen_invocations: HashSet::new(),
        emitted_calls: HashMap::new(),
        active: None,
        compacted_history: None,
        client_seq_acked: 0,
    };
    let status = run.drive(&mut input, cancelled).await;
    let run_id = run.identity.run_id.clone();
    drop(run);
    let _ = output.send(RunEvent::End(run_id, status)).await;
}

struct Run<'a> {
    registry: TransportRegistry,
    identity: ri::AgentWebSocketRunIdentity,
    output: &'a mpsc::Sender<RunEvent>,
    selection: Option<ModelSpec>,
    conversation: Option<String>,
    invocation_count: u64,
    seen_invocations: HashSet<String>,
    emitted_calls: HashMap<String, ToolCallContent>,
    active: Option<Invocation>,
    compacted_history: Option<Compaction>,
    client_seq_acked: u64,
}

struct Invocation {
    id: String,
    stream: ProviderStream,
    encoder: response::Encoder,
    context_window: Option<u64>,
    _cancel_on_drop: DropGuard,
    recovery: Option<ModelInvocation>,
    compaction: Option<Compaction>,
}

impl Run<'_> {
    async fn drive(
        &mut self,
        input: &mut mpsc::Receiver<RunInput>,
        cancelled: CancellationToken,
    ) -> RunStatus {
        let mut input_open = true;
        let mut handshaken = false;
        loop {
            if !input_open && self.active.is_none() {
                return if handshaken {
                    RunStatus::OK
                } else {
                    RunStatus::invalid("首条消息必须是推理握手。")
                };
            }
            tokio::select! {
                biased;
                () = cancelled.cancelled() => return RunStatus::CANCELLED,
                command = input.recv(), if input_open => {
                    match command {
                        Some(command) => {
                            let is_handshake =
                                matches!(&command.message, Client::RunRequest(_));
                            if !handshaken && !is_handshake {
                                return RunStatus::invalid("首条消息必须是推理握手。");
                            }
                            if is_handshake {
                                handshaken = true;
                            }
                            match self.command(command).await {
                                Ok(Some(status)) => return status,
                                Ok(None) => {}
                                Err(()) => return RunStatus::CANCELLED,
                            }
                        }
                        None => input_open = false,
                    }
                }
                event = async { self.active.as_mut().unwrap().stream.next().await }, if self.active.is_some() => {
                    if self.provider_event(event).await.is_err() {
                        return RunStatus::CANCELLED;
                    }
                }
            }
        }
    }

    async fn emit(&mut self, message: Server) -> Result<(), ()> {
        self.output
            .send(RunEvent::Message(
                self.identity.run_id.clone(),
                ri::RunInferenceServerMessage {
                    seq: 0,
                    message: Some(message),
                },
            ))
            .await
            .map_err(|_| ())
    }

    async fn command(&mut self, input: RunInput) -> Result<Option<RunStatus>, ()> {
        self.client_seq_acked = self.client_seq_acked.max(input.seq);
        let command = input.message;
        match command {
            Client::RunRequest(run) => {
                if self.selection.is_some() {
                    return Ok(Some(RunStatus::invalid("本次运行已选定模型。")));
                }
                if let Err(error) = self.registry.require_active_license().await {
                    tracing::warn!(%error, "RunInference license check failed");
                    return Ok(Some(RunStatus::NO_LICENSE));
                }
                let Some(requested) = run.requested_model else {
                    return Ok(Some(RunStatus::invalid(
                        "请在客户端选择 Cursor Way 中已配置的模型。",
                    )));
                };
                let selection = match request::select(&self.registry, requested).await {
                    Ok(selection) => selection,
                    Err(error) => {
                        tracing::warn!(%error, "RunInference model selection failed");
                        return Ok(Some(RunStatus::invalid(
                            "请在 Cursor Way 配置上游，并在客户端选择该模型。",
                        )));
                    }
                };
                self.conversation = Some(run.conversation_id).filter(|id| !id.is_empty());
                tracing::info!(
                    request_id = %self.identity.request_id,
                    model_id = %selection.spec.model_id,
                    "routing Cursor RunInference to BYOK provider"
                );
                self.selection = Some(selection.spec);
                self.emit(Server::RunReady(selection.ready)).await?;
            }
            Client::InvokeModel(invoke) => {
                let id = invoke.invocation_id.clone();
                if self.seen_invocations.contains(&id) {
                    return Ok(None);
                }
                if id.is_empty() || id.len() > 128 {
                    return Ok(Some(RunStatus::invalid("模型调用标识无效，请重试。")));
                }
                // A client may never reuse an invocation ID, including after it ends.
                if self.seen_invocations.len() >= 1024 {
                    return Ok(Some(RunStatus {
                        code: 8,
                        message: "本次运行的模型调用次数过多，请新建对话。",
                    }));
                }
                self.seen_invocations.insert(id.clone());
                if invoke.delta_base.is_some() {
                    self.emit(response::invocation_delta_refused(&id)).await?;
                    return Ok(None);
                }
                if let Err(error) = self.start_invocation(invoke).await {
                    self.emit(response::invocation_end(
                        &id,
                        Some(response::invocation_error(&error)),
                    ))
                    .await?;
                } else {
                    self.emit(response::opening(&id)).await?;
                }
            }
            Client::CancelInvocation(cancel) => {
                if self
                    .active
                    .as_ref()
                    .is_some_and(|active| active.id == cancel.invocation_id)
                {
                    self.active.take();
                    let error = response::invocation_error(&Error::Cancelled);
                    self.emit(response::invocation_end(&cancel.invocation_id, Some(error)))
                        .await?;
                }
            }
            Client::FinishRun(finish) => {
                let status = if finish.aborted {
                    RunStatus::CANCELLED
                } else {
                    RunStatus::OK
                };
                return Ok(Some(status));
            }
            Client::ClientHeartbeat(_) => {
                self.emit(Server::Heartbeat(ri::RunInferenceHeartbeat {
                    client_seq_acked: self.client_seq_acked,
                    ..Default::default()
                }))
                .await?;
            }
            Client::AgentEvent(_)
            | Client::RunRequestLog(_)
            | Client::ClientFirstCallTimings(_)
            | Client::DeltaBaseSeed(_) => {}
            Client::ResolveSubagentModels(resolve) => {
                let resolved = resolve
                    .requested_models
                    .into_iter()
                    .map(|requested| {
                        let resolved_slug = self
                            .selection
                            .as_ref()
                            .map(|selection| selection.model_id.clone());
                        ri::RunInferenceResolvedSubagentModel {
                            requested,
                            resolved_slug,
                            policy: None,
                        }
                    })
                    .collect();
                self.emit(Server::SubagentModelsResolved(
                    ri::RunInferenceSubagentModelsResolved {
                        resolution_id: resolve.resolution_id,
                        models: resolved,
                    },
                ))
                .await?;
            }
            Client::Resume(_) => {
                self.emit(Server::Heartbeat(ri::RunInferenceHeartbeat {
                    resume_result: Some(ri::RunInferenceResumeResult {
                        outcome: ri::RunInferenceResumeOutcome::Unknown as i32,
                        client_seq_acked: self.client_seq_acked,
                    }),
                    ..Default::default()
                }))
                .await?;
            }
        }
        Ok(None)
    }

    async fn start_invocation(&mut self, invoke: ri::RunInferenceInvokeModel) -> Result<()> {
        if self.active.is_some() {
            return Err(Error::Protocol(
                "上一条模型调用尚未完成，请稍后重试。".into(),
            ));
        }
        let Some(mut model) = self.selection.clone() else {
            return Err(Error::Protocol("请先选择模型，再开始对话。".into()));
        };
        if invoke.delta_base.is_some() {
            return Err(Error::Protocol(
                "此推理请求使用了未协商的消息格式，请新建对话后重试。".into(),
            ));
        }
        let wire = match (invoke.request, invoke.compressed_request) {
            (Some(request), None) => request,
            (None, Some(compressed)) => encoding::decompress(compressed).await?,
            (None, None) => return Err(Error::Protocol("模型调用缺少请求内容，请重试。".into())),
            (Some(_), Some(_)) => {
                return Err(Error::Protocol(
                    "模型调用包含冲突的请求内容，请重试。".into(),
                ))
            }
        };
        let requested = wire.requested_model.clone().or_else(|| {
            wire.model_id
                .as_ref()
                .filter(|id| !id.is_empty() && **id != model.model_id)
                .map(|id| ri::InferenceRequestedModel {
                    model_id: id.clone(),
                    ..Default::default()
                })
        });
        if let Some(requested) = requested.filter(|request| !request.model_id.is_empty()) {
            model = request::select(&self.registry, requested).await?.spec;
        }
        let conversation = wire.conversation_id.clone().filter(|id| !id.is_empty());
        let context_window = model.context_window_tokens;
        let mut request = request::project(wire, model, &self.emitted_calls)?;
        // Some runs supply their conversation ID only on the first invocation.
        // Bind it after successful projection so malformed input cannot claim it.
        if self.conversation.is_none() {
            self.conversation = conversation;
        }
        let already_compacted = self
            .compacted_history
            .as_ref()
            .is_some_and(|compaction| compaction.apply(&mut request));
        self.invocation_count += 1;
        let invocation = ModelInvocation {
            call_id: uuid::Uuid::new_v4().to_string(),
            run_id: self.identity.request_id.clone(),
            use_conversation_cache_key: self.conversation.is_some(),
            conversation_id: self
                .conversation
                .clone()
                .unwrap_or_else(|| self.identity.request_id.clone()),
            provider_call_index: self.invocation_count,
            request,
        };
        let recovery = (!already_compacted).then(|| invocation.clone());
        self.active = Some(self.invocation(
            invoke.invocation_id,
            invocation,
            context_window,
            recovery,
            None,
        ));
        Ok(())
    }

    fn invocation(
        &self,
        id: String,
        invocation: ModelInvocation,
        context_window: Option<u64>,
        recovery: Option<ModelInvocation>,
        compaction: Option<Compaction>,
    ) -> Invocation {
        let token = CancellationToken::new();
        Invocation {
            id,
            stream: self.registry.provider().stream(invocation, token.clone()),
            encoder: response::Encoder::default(),
            context_window,
            _cancel_on_drop: token.drop_guard(),
            recovery,
            compaction,
        }
    }

    async fn provider_event(&mut self, event: Option<Result<ModelEvent>>) -> Result<(), ()> {
        let event = match event {
            Some(Ok(ModelEvent::Done(FinishReason::Length))) => Err(Error::Provider(
                "model stopped before completing the response".into(),
            )),
            Some(event) => event,
            None => Err(Error::Provider("provider stream ended without Done".into())),
        };
        let active = self.active.as_mut().expect("polled an active invocation");
        let id = active.id.clone();
        match event {
            Ok(event) => {
                if matches!(
                    event,
                    ModelEvent::TextDelta(_)
                        | ModelEvent::ThinkingDelta(_)
                        | ModelEvent::ToolCallStart { .. }
                ) {
                    active.recovery = None;
                }
                let done = matches!(event, ModelEvent::Done(_));
                let wire = active.encoder.event(event, active.context_window);
                if done {
                    for call in active.encoder.completed_calls() {
                        self.emitted_calls.insert(call.call_id.clone(), call);
                    }
                    if let Some(compaction) = active.compaction.take() {
                        self.compacted_history = Some(compaction);
                    }
                    self.active.take();
                }
                if let Some(wire) = wire {
                    self.emit(response::invocation_response(&id, wire)).await?;
                }
                if done {
                    self.emit(response::invocation_end(&id, None)).await?;
                }
            }
            Err(error) => {
                let recovery = if matches!(&error, Error::Provider(message) if crate::run::is_context_overflow(message))
                {
                    active.recovery.take().and_then(|invocation| {
                        let compaction = Compaction::new(&invocation.request)?;
                        Some((invocation, compaction))
                    })
                } else {
                    None
                };
                if let Some((mut invocation, compaction)) = recovery {
                    let context_window = active.context_window;
                    compaction.apply(&mut invocation.request);
                    self.invocation_count += 1;
                    invocation.provider_call_index = self.invocation_count;
                    invocation.call_id = uuid::Uuid::new_v4().to_string();
                    tracing::info!(invocation_id = %id, "retrying with compacted RunInference history");
                    self.active = Some(self.invocation(
                        id,
                        invocation,
                        context_window,
                        None,
                        Some(compaction),
                    ));
                    return Ok(());
                }
                self.active.take();
                let failure = response::invocation_error(&error);
                if let Some(frame) = response::stream_error(&id, &error, &failure) {
                    self.emit(frame).await?;
                }
                self.emit(response::invocation_end(&id, Some(failure)))
                    .await?;
            }
        }
        Ok(())
    }
}
