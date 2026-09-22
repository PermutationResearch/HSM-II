//! Agent Substrate Environment API gRPC transport.
//!
//! Protocol service names, messages, and field numbers are implemented from the
//! public Apache-2.0 schemas in `agent-substrate/env` (`env.proto` and
//! `guest.proto`) at the revision pinned by
//! `wolfiesch/pi-agent-substrate` commit `19c9474eefbb42d0fb54879267cf0be6b23d862c`.
//! This is a first-party Rust implementation, not a copy of the Pi extension.

use super::{
    AgentSubstrateConfig, AgentSubstrateTransport, EnvironmentStatus, EnvironmentTemplate,
    ProcessOutput, ProcessStatus, RemoteEnvironment, RemoteProcess,
};
use std::collections::HashMap;
use std::time::Duration;
use tonic::{
    client::Grpc,
    codec::ProstCodec,
    codegen::http::uri::PathAndQuery,
    metadata::MetadataValue,
    transport::{Channel, Endpoint},
    Request,
};

const CREATE_ENVIRONMENT_PATH: &str = "/ateenv.v1alpha.EnvironmentService/CreateEnvironment";
const GET_ENVIRONMENT_PATH: &str = "/ateenv.v1alpha.EnvironmentService/GetEnvironment";
const SUSPEND_ENVIRONMENT_PATH: &str = "/ateenv.v1alpha.EnvironmentService/SuspendEnvironment";
const DELETE_ENVIRONMENT_PATH: &str = "/ateenv.v1alpha.EnvironmentService/DeleteEnvironment";
const START_PROCESS_PATH: &str = "/ateenv.v1alpha.ProcessService/StartProcess";
const GET_PROCESS_PATH: &str = "/ateenv.v1alpha.ProcessService/GetProcess";
const STREAM_PROCESS_OUTPUTS_PATH: &str = "/ateenv.v1alpha.ProcessService/StreamProcessOutputs";
const KILL_PROCESS_PATH: &str = "/ateenv.v1alpha.ProcessService/KillProcess";
const READ_FILE_PATH: &str = "/ateenv.v1alpha.FileSystemService/ReadFile";
const WRITE_FILE_PATH: &str = "/ateenv.v1alpha.FileSystemService/WriteFile";
const WRITE_CHUNK_BYTES: usize = 64 * 1024;

pub(crate) struct GrpcAgentSubstrateTransport {
    config: AgentSubstrateConfig,
}

impl GrpcAgentSubstrateTransport {
    pub(crate) fn from_environment() -> Result<Self, String> {
        Ok(Self {
            config: AgentSubstrateConfig::from_environment()?,
        })
    }

    async fn client(&self) -> Result<Grpc<Channel>, String> {
        let endpoint = Endpoint::from_shared(self.config.endpoint.clone())
            .map_err(|_| "Agent Substrate endpoint configuration is invalid".to_string())?
            .connect_timeout(self.config.timeout)
            .timeout(self.config.timeout);
        let channel = endpoint
            .connect()
            .await
            .map_err(|_| "Agent Substrate connection failed".to_string())?;
        Ok(Grpc::new(channel))
    }

    fn request<T>(
        &self,
        message: T,
        environment_id: Option<&str>,
        timeout: Duration,
    ) -> Result<Request<T>, String> {
        let mut request = Request::new(message);
        request.set_timeout(timeout);
        if let Some(token) = &self.config.token {
            let authorization = format!("Bearer {token}")
                .parse::<MetadataValue<_>>()
                .map_err(|_| "Agent Substrate authorization metadata is invalid".to_string())?;
            request
                .metadata_mut()
                .insert("authorization", authorization);
        }
        if let Some(environment_id) = environment_id {
            let environment_id = environment_id
                .parse::<MetadataValue<_>>()
                .map_err(|_| "Agent Substrate environment identity is invalid".to_string())?;
            let atespace = self
                .config
                .atespace
                .parse::<MetadataValue<_>>()
                .map_err(|_| "Agent Substrate atespace metadata is invalid".to_string())?;
            request.metadata_mut().insert("x-env-id", environment_id);
            request.metadata_mut().insert("x-env-atespace", atespace);
        }
        Ok(request)
    }

    async fn ready(&self, client: &mut Grpc<Channel>) -> Result<(), String> {
        client
            .ready()
            .await
            .map_err(|_| "Agent Substrate RPC service is not ready".to_string())
    }
}

#[async_trait::async_trait]
impl AgentSubstrateTransport for GrpcAgentSubstrateTransport {
    async fn create(
        &self,
        environment_id: &str,
        template: EnvironmentTemplate,
    ) -> Result<RemoteEnvironment, String> {
        let request = self.request(
            CreateEnvironmentRequest {
                id: environment_id.to_string(),
                atespace: self.config.atespace.clone(),
                template: Some(Template {
                    name: template.name,
                    atespace: template.atespace,
                }),
            },
            None,
            self.config.timeout,
        )?;
        let mut client = self.client().await?;
        self.ready(&mut client).await?;
        let response = client
            .unary(
                request,
                PathAndQuery::from_static(CREATE_ENVIRONMENT_PATH),
                ProstCodec::<CreateEnvironmentRequest, CreateEnvironmentResponse>::default(),
            )
            .await
            .map_err(rpc_error)?
            .into_inner();
        environment_from_response(response.environment, environment_id, &self.config.atespace)
    }

    async fn status(&self, environment_id: &str) -> Result<RemoteEnvironment, String> {
        let request = self.request(
            GetEnvironmentRequest {
                id: environment_id.to_string(),
                atespace: self.config.atespace.clone(),
            },
            None,
            self.config.timeout,
        )?;
        let mut client = self.client().await?;
        self.ready(&mut client).await?;
        let response = client
            .unary(
                request,
                PathAndQuery::from_static(GET_ENVIRONMENT_PATH),
                ProstCodec::<GetEnvironmentRequest, GetEnvironmentResponse>::default(),
            )
            .await
            .map_err(rpc_error)?
            .into_inner();
        environment_from_response(response.environment, environment_id, &self.config.atespace)
    }

    async fn suspend(&self, environment_id: &str) -> Result<(), String> {
        let request = self.request(
            SuspendEnvironmentRequest {
                id: environment_id.to_string(),
                atespace: self.config.atespace.clone(),
            },
            None,
            self.config.timeout,
        )?;
        let mut client = self.client().await?;
        self.ready(&mut client).await?;
        client
            .unary(
                request,
                PathAndQuery::from_static(SUSPEND_ENVIRONMENT_PATH),
                ProstCodec::<SuspendEnvironmentRequest, SuspendEnvironmentResponse>::default(),
            )
            .await
            .map_err(rpc_error)?;
        Ok(())
    }

    async fn delete(&self, environment_id: &str) -> Result<(), String> {
        let request = self.request(
            DeleteEnvironmentRequest {
                id: environment_id.to_string(),
                atespace: self.config.atespace.clone(),
            },
            None,
            self.config.timeout,
        )?;
        let mut client = self.client().await?;
        self.ready(&mut client).await?;
        client
            .unary(
                request,
                PathAndQuery::from_static(DELETE_ENVIRONMENT_PATH),
                ProstCodec::<DeleteEnvironmentRequest, DeleteEnvironmentResponse>::default(),
            )
            .await
            .map_err(rpc_error)?;
        Ok(())
    }

    async fn read(
        &self,
        environment_id: &str,
        path: &str,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, String> {
        let request = self.request(
            ReadFileRequest {
                path: path.to_string(),
            },
            Some(environment_id),
            timeout,
        )?;
        let mut client = self.client().await?;
        self.ready(&mut client).await?;
        let mut stream = client
            .server_streaming(
                request,
                PathAndQuery::from_static(READ_FILE_PATH),
                ProstCodec::<ReadFileRequest, FileChunk>::default(),
            )
            .await
            .map_err(rpc_error)?
            .into_inner();
        let mut content = Vec::new();
        while let Some(chunk) = stream.message().await.map_err(rpc_error)? {
            if chunk.data.len() > max_bytes.saturating_sub(content.len()) {
                return Err(format!(
                    "remote file exceeds the {max_bytes}-byte read limit; use a narrower remote command"
                ));
            }
            content.extend_from_slice(&chunk.data);
        }
        Ok(content)
    }

    async fn write(
        &self,
        environment_id: &str,
        path: &str,
        content: Vec<u8>,
        timeout: Duration,
    ) -> Result<u64, String> {
        let requests = write_requests(path, content);
        let request = self.request(tokio_stream::iter(requests), Some(environment_id), timeout)?;
        let mut client = self.client().await?;
        self.ready(&mut client).await?;
        let response = client
            .client_streaming(
                request,
                PathAndQuery::from_static(WRITE_FILE_PATH),
                ProstCodec::<WriteFileRequest, WriteFileResponse>::default(),
            )
            .await
            .map_err(rpc_error)?
            .into_inner();
        u64::try_from(response.bytes_written)
            .map_err(|_| "Agent Substrate returned a negative byte count".to_string())
    }

    async fn start(
        &self,
        environment_id: &str,
        command: Vec<String>,
        cwd: Option<String>,
    ) -> Result<String, String> {
        let request = self.request(
            StartProcessRequest {
                command,
                cwd: cwd.unwrap_or_default(),
                env: HashMap::new(),
            },
            Some(environment_id),
            self.config.timeout,
        )?;
        let mut client = self.client().await?;
        self.ready(&mut client).await?;
        let response = client
            .unary(
                request,
                PathAndQuery::from_static(START_PROCESS_PATH),
                ProstCodec::<StartProcessRequest, StartProcessResponse>::default(),
            )
            .await
            .map_err(rpc_error)?
            .into_inner();
        required_remote_string(response.process_id, "process_id")
    }

    async fn process(
        &self,
        environment_id: &str,
        process_id: &str,
    ) -> Result<RemoteProcess, String> {
        let request = self.request(
            GetProcessRequest {
                process_id: process_id.to_string(),
            },
            Some(environment_id),
            self.config.timeout,
        )?;
        let mut client = self.client().await?;
        self.ready(&mut client).await?;
        let response = client
            .unary(
                request,
                PathAndQuery::from_static(GET_PROCESS_PATH),
                ProstCodec::<GetProcessRequest, Process>::default(),
            )
            .await
            .map_err(rpc_error)?
            .into_inner();
        let process = process_from_proto(response)?;
        if process.process_id != process_id {
            return Err("Agent Substrate returned a mismatched process identity".to_string());
        }
        Ok(process)
    }

    async fn outputs(
        &self,
        environment_id: &str,
        process_id: &str,
        follow: bool,
        stdout_offset: u64,
        stderr_offset: u64,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<ProcessOutput, String> {
        let request = self.request(
            StreamProcessOutputsRequest {
                process_id: process_id.to_string(),
                stdout_offset: i64::try_from(stdout_offset).map_err(|_| {
                    "stdout_offset exceeds the Agent Substrate protocol limit".to_string()
                })?,
                stderr_offset: i64::try_from(stderr_offset).map_err(|_| {
                    "stderr_offset exceeds the Agent Substrate protocol limit".to_string()
                })?,
                follow,
            },
            Some(environment_id),
            timeout,
        )?;
        let mut client = self.client().await?;
        self.ready(&mut client).await?;
        let mut stream = client
            .server_streaming(
                request,
                PathAndQuery::from_static(STREAM_PROCESS_OUTPUTS_PATH),
                ProstCodec::<StreamProcessOutputsRequest, OutputChunk>::default(),
            )
            .await
            .map_err(rpc_error)?
            .into_inner();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut remaining = max_bytes;
        let mut truncated = false;
        while let Some(chunk) = stream.message().await.map_err(rpc_error)? {
            let accepted = if chunk.data.len() > remaining {
                truncated = true;
                &chunk.data[..remaining]
            } else {
                &chunk.data
            };
            match OutputSource::try_from(chunk.source).unwrap_or(OutputSource::Unspecified) {
                OutputSource::Stdout => stdout.extend_from_slice(accepted),
                OutputSource::Stderr => stderr.extend_from_slice(accepted),
                OutputSource::Unspecified => {
                    return Err("Agent Substrate returned an invalid output source".to_string())
                }
            }
            remaining = remaining.saturating_sub(accepted.len());
            if truncated {
                break;
            }
        }
        let stdout_offset = stdout_offset.saturating_add(stdout.len() as u64);
        let stderr_offset = stderr_offset.saturating_add(stderr.len() as u64);
        Ok(ProcessOutput {
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            stdout_offset,
            stderr_offset,
            truncated,
        })
    }

    async fn kill(&self, environment_id: &str, process_id: &str) -> Result<i32, String> {
        let request = self.request(
            KillProcessRequest {
                process_id: process_id.to_string(),
            },
            Some(environment_id),
            self.config.timeout,
        )?;
        let mut client = self.client().await?;
        self.ready(&mut client).await?;
        let response = client
            .unary(
                request,
                PathAndQuery::from_static(KILL_PROCESS_PATH),
                ProstCodec::<KillProcessRequest, KillProcessResponse>::default(),
            )
            .await
            .map_err(rpc_error)?
            .into_inner();
        Ok(response.exit_code)
    }
}

fn rpc_error(status: tonic::Status) -> String {
    format!("Agent Substrate RPC failed (code={:?})", status.code())
}

fn required_remote_string(value: String, field: &str) -> Result<String, String> {
    if value.is_empty() {
        Err(format!("Agent Substrate response omitted {field}"))
    } else {
        Ok(value)
    }
}

fn environment_from_response(
    environment: Option<Environment>,
    expected_id: &str,
    expected_atespace: &str,
) -> Result<RemoteEnvironment, String> {
    let environment =
        environment.ok_or_else(|| "Agent Substrate response omitted environment".to_string())?;
    if environment.id != expected_id || environment.atespace != expected_atespace {
        return Err("Agent Substrate returned a mismatched environment identity".to_string());
    }
    Ok(RemoteEnvironment {
        id: environment.id,
        atespace: environment.atespace,
        status: match EnvironmentStatusProto::try_from(environment.status)
            .unwrap_or(EnvironmentStatusProto::Unspecified)
        {
            EnvironmentStatusProto::Unspecified => EnvironmentStatus::Unspecified,
            EnvironmentStatusProto::Resuming => EnvironmentStatus::Resuming,
            EnvironmentStatusProto::Running => EnvironmentStatus::Running,
            EnvironmentStatusProto::Suspending => EnvironmentStatus::Suspending,
            EnvironmentStatusProto::Suspended => EnvironmentStatus::Suspended,
            EnvironmentStatusProto::Pausing => EnvironmentStatus::Pausing,
            EnvironmentStatusProto::Paused => EnvironmentStatus::Paused,
            EnvironmentStatusProto::Crashed => EnvironmentStatus::Crashed,
            EnvironmentStatusProto::Deleting => EnvironmentStatus::Deleting,
        },
    })
}

fn process_from_proto(process: Process) -> Result<RemoteProcess, String> {
    Ok(RemoteProcess {
        process_id: required_remote_string(process.process_id, "process_id")?,
        status: match ProcessStatusProto::try_from(process.status)
            .unwrap_or(ProcessStatusProto::Unspecified)
        {
            ProcessStatusProto::Unspecified => ProcessStatus::Unspecified,
            ProcessStatusProto::Running => ProcessStatus::Running,
            ProcessStatusProto::Completed => ProcessStatus::Completed,
            ProcessStatusProto::Failed => ProcessStatus::Failed,
            ProcessStatusProto::Terminated => ProcessStatus::Terminated,
        },
        exit_code: process.exit_code,
    })
}

fn write_requests(path: &str, content: Vec<u8>) -> Vec<WriteFileRequest> {
    if content.is_empty() {
        return vec![WriteFileRequest {
            path: path.to_string(),
            chunk: Vec::new(),
            mode: 0,
        }];
    }
    content
        .chunks(WRITE_CHUNK_BYTES)
        .enumerate()
        .map(|(index, chunk)| WriteFileRequest {
            path: if index == 0 {
                path.to_string()
            } else {
                String::new()
            },
            chunk: chunk.to_vec(),
            mode: 0,
        })
        .collect()
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct Template {
    #[prost(string, tag = "1")]
    name: String,
    #[prost(string, tag = "2")]
    atespace: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct Environment {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(string, tag = "2")]
    atespace: String,
    #[prost(message, optional, tag = "3")]
    _template: Option<Template>,
    #[prost(enumeration = "EnvironmentStatusProto", tag = "4")]
    status: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ::prost::Enumeration)]
#[repr(i32)]
enum EnvironmentStatusProto {
    Unspecified = 0,
    Resuming = 1,
    Running = 2,
    Suspending = 3,
    Suspended = 4,
    Pausing = 5,
    Paused = 6,
    Crashed = 7,
    Deleting = 8,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct CreateEnvironmentRequest {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(string, tag = "2")]
    atespace: String,
    #[prost(message, optional, tag = "3")]
    template: Option<Template>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct CreateEnvironmentResponse {
    #[prost(message, optional, tag = "1")]
    environment: Option<Environment>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct GetEnvironmentRequest {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(string, tag = "2")]
    atespace: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct GetEnvironmentResponse {
    #[prost(message, optional, tag = "1")]
    environment: Option<Environment>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct SuspendEnvironmentRequest {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(string, tag = "2")]
    atespace: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct SuspendEnvironmentResponse {}

#[derive(Clone, PartialEq, ::prost::Message)]
struct DeleteEnvironmentRequest {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(string, tag = "2")]
    atespace: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct DeleteEnvironmentResponse {}

#[derive(Clone, PartialEq, ::prost::Message)]
struct StartProcessRequest {
    #[prost(string, repeated, tag = "1")]
    command: Vec<String>,
    #[prost(string, tag = "2")]
    cwd: String,
    #[prost(map = "string, string", tag = "3")]
    env: HashMap<String, String>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct StartProcessResponse {
    #[prost(string, tag = "1")]
    process_id: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct Process {
    #[prost(string, tag = "1")]
    process_id: String,
    #[prost(enumeration = "ProcessStatusProto", tag = "2")]
    status: i32,
    #[prost(int32, tag = "3")]
    exit_code: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ::prost::Enumeration)]
#[repr(i32)]
enum ProcessStatusProto {
    Unspecified = 0,
    Running = 1,
    Completed = 2,
    Failed = 3,
    Terminated = 4,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct GetProcessRequest {
    #[prost(string, tag = "1")]
    process_id: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct StreamProcessOutputsRequest {
    #[prost(string, tag = "1")]
    process_id: String,
    #[prost(int64, tag = "2")]
    stdout_offset: i64,
    #[prost(int64, tag = "3")]
    stderr_offset: i64,
    #[prost(bool, tag = "4")]
    follow: bool,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct OutputChunk {
    #[prost(enumeration = "OutputSource", tag = "1")]
    source: i32,
    #[prost(bytes = "vec", tag = "2")]
    data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ::prost::Enumeration)]
#[repr(i32)]
enum OutputSource {
    Unspecified = 0,
    Stdout = 1,
    Stderr = 2,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct KillProcessRequest {
    #[prost(string, tag = "1")]
    process_id: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct KillProcessResponse {
    #[prost(int32, tag = "1")]
    exit_code: i32,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct ReadFileRequest {
    #[prost(string, tag = "1")]
    path: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct FileChunk {
    #[prost(bytes = "vec", tag = "1")]
    data: Vec<u8>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct WriteFileRequest {
    #[prost(string, tag = "1")]
    path: String,
    #[prost(bytes = "vec", tag = "2")]
    chunk: Vec<u8>,
    #[prost(uint32, tag = "3")]
    mode: u32,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct WriteFileResponse {
    #[prost(int64, tag = "1")]
    bytes_written: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_chunks_name_only_the_first_message() {
        let chunks = write_requests("/workspace/file.txt", vec![7; WRITE_CHUNK_BYTES + 1]);

        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].path, "/workspace/file.txt");
        assert!(chunks[1].path.is_empty());
        assert_eq!(
            chunks.iter().map(|chunk| chunk.chunk.len()).sum::<usize>(),
            WRITE_CHUNK_BYTES + 1
        );
    }

    #[test]
    fn environment_identity_mismatch_is_rejected() {
        let result = environment_from_response(
            Some(Environment {
                id: "wrong".to_string(),
                atespace: "ate-env".to_string(),
                _template: None,
                status: EnvironmentStatusProto::Running as i32,
            }),
            "expected",
            "ate-env",
        );

        assert!(result.is_err());
    }
}
