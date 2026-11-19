//! Minimal in-process gRPC test server shared by the integration tests and
//! the standalone `pharago-test-grpc` binary: a programmatic
//! FileDescriptorSet (no protoc) served by tonic, together with
//! tonic-reflection so yaak-grpc's reflection-based client can discover the
//! schema. Service "test.v1.Echo" with:
//! - Unary(EchoRequest) returns (EchoResponse)
//! - ServerStream(EchoRequest) returns (stream EchoResponse) — 3 messages
//! - Slow(EchoRequest) returns (EchoResponse) — sleeps 2s (deadline tests)

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use tonic::body::Body;
use tonic::codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder};
use tonic::metadata::MetadataMap;
use tonic::server::{Grpc as ServerGrpc, NamedService, ServerStreamingService, UnaryService};
use tonic::{Code, Request, Response, Status};
use tonic_reflection::server::Builder as ReflectionBuilder;
use yaak_grpc::prost_reflect::bytes::{Buf, BufMut};
use yaak_grpc::prost_reflect::prost::Message;
use yaak_grpc::prost_reflect::prost_types::{
    DescriptorProto, FieldDescriptorProto, FileDescriptorProto, FileDescriptorSet,
    MethodDescriptorProto, ServiceDescriptorProto,
    field_descriptor_proto::{Label, Type},
};
use yaak_grpc::prost_reflect::{
    DescriptorPool, DynamicMessage, MessageDescriptor, Value as FieldValue,
};

const PACKAGE: &str = "test.v1";
const SERVICE: &str = "test.v1.Echo";

#[derive(Clone)]
pub struct TestGrpcServer {
    pub addr: String,
}

pub async fn spawn() -> TestGrpcServer {
    spawn_on("127.0.0.1:0").await
}

/// Spawn the echo service on an explicit address (the binary uses this for a
/// fixed `PORT`).
pub async fn spawn_on(addr: &str) -> TestGrpcServer {
    let fds = descriptor_set();
    let pool = DescriptorPool::from_file_descriptor_set(fds.clone()).expect("valid descriptor set");
    let encoded = fds.encode_to_vec();

    let reflection_v1 = ReflectionBuilder::configure()
        .register_encoded_file_descriptor_set(&encoded)
        .build_v1()
        .expect("reflection service");

    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);

    tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(reflection_v1)
            .add_service(EchoSvc { pool })
            .serve_with_incoming(incoming)
            .await
            .expect("grpc server");
    });

    TestGrpcServer { addr: format!("http://{addr}") }
}

pub fn echo_request_json(text: &str) -> String {
    format!(r#"{{"text":"{text}"}}"#)
}

fn descriptor_set() -> FileDescriptorSet {
    let field = |name: &str, number: i32, ty: Type| FieldDescriptorProto {
        name: Some(name.to_string()),
        number: Some(number),
        label: Some(Label::Optional as i32),
        r#type: Some(ty as i32),
        ..Default::default()
    };
    let message = |name: &str, fields: Vec<FieldDescriptorProto>| DescriptorProto {
        name: Some(name.to_string()),
        field: fields,
        ..Default::default()
    };
    let method = |name: &str, server_streaming: bool| MethodDescriptorProto {
        name: Some(name.to_string()),
        input_type: Some(format!(".{PACKAGE}.EchoRequest")),
        output_type: Some(format!(".{PACKAGE}.EchoResponse")),
        server_streaming: Some(server_streaming),
        ..Default::default()
    };

    FileDescriptorSet {
        file: vec![FileDescriptorProto {
            name: Some("test.proto".to_string()),
            package: Some(PACKAGE.to_string()),
            syntax: Some("proto3".to_string()),
            message_type: vec![
                message("EchoRequest", vec![field("text", 1, Type::String)]),
                message(
                    "EchoResponse",
                    vec![
                        field("text", 1, Type::String),
                        field("index", 2, Type::Int32),
                    ],
                ),
            ],
            service: vec![ServiceDescriptorProto {
                name: Some("Echo".to_string()),
                method: vec![
                    method("Unary", false),
                    method("ServerStream", true),
                    method("Slow", false),
                ],
                ..Default::default()
            }],
            ..Default::default()
        }],
    }
}

fn response_message(desc: &MessageDescriptor, text: &str, index: i32) -> DynamicMessage {
    let mut msg = DynamicMessage::new(desc.clone());
    msg.set_field_by_name("text", FieldValue::String(text.to_string()));
    msg.set_field_by_name("index", FieldValue::I32(index));
    msg
}

/// DynamicMessage codec for tonic's server plumbing (mirrors yaak-grpc's own
/// DynamicCodec, which is private).
struct DynCodec {
    desc: MessageDescriptor,
}

impl Codec for DynCodec {
    type Encode = DynamicMessage;
    type Decode = DynamicMessage;
    type Encoder = DynCodecHalf;
    type Decoder = DynCodecHalf;

    fn encoder(&mut self) -> Self::Encoder {
        DynCodecHalf { desc: self.desc.clone() }
    }
    fn decoder(&mut self) -> Self::Decoder {
        DynCodecHalf { desc: self.desc.clone() }
    }
}

struct DynCodecHalf {
    desc: MessageDescriptor,
}

impl Encoder for DynCodecHalf {
    type Item = DynamicMessage;
    type Error = Status;

    fn encode(&mut self, item: Self::Item, dst: &mut EncodeBuf<'_>) -> Result<(), Status> {
        let mut buf = Vec::new();
        item.encode(&mut buf).map_err(|e| Status::internal(e.to_string()))?;
        dst.put_slice(&buf);
        Ok(())
    }
}

impl Decoder for DynCodecHalf {
    type Item = DynamicMessage;
    type Error = Status;

    fn decode(&mut self, src: &mut DecodeBuf<'_>) -> Result<Option<Self::Item>, Status> {
        let msg = DynamicMessage::decode(self.desc.clone(), src.copy_to_bytes(src.remaining()))
            .map_err(|e| Status::internal(e.to_string()))?;
        Ok(Some(msg))
    }
}

#[derive(Clone)]
struct EchoSvc {
    pool: DescriptorPool,
}

impl NamedService for EchoSvc {
    const NAME: &'static str = SERVICE;
}

impl tower_service::Service<http::Request<Body>> for EchoSvc {
    type Response = http::Response<Body>;
    type Error = std::convert::Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: http::Request<Body>) -> Self::Future {
        Box::pin(dispatch(self.pool.clone(), req))
    }
}

async fn dispatch(
    pool: DescriptorPool,
    req: http::Request<Body>,
) -> Result<http::Response<Body>, std::convert::Infallible> {
    let method_name = req.uri().path().rsplit('/').next().unwrap_or("").to_string();
    let service = pool.get_service_by_name(SERVICE).unwrap();
    let Some(method) = service.methods().find(|m| m.name() == method_name) else {
        let status = Status::unimplemented(format!("unknown method {method_name}"));
        return Ok(status.into_http());
    };

    let input_desc = method.input();
    let output_desc = method.output();
    let mut grpc = ServerGrpc::new(DynCodec { desc: input_desc });

    Ok(match method_name.as_str() {
        "Unary" => grpc.unary(UnaryEcho { output_desc }, req).await,
        "Slow" => grpc.unary(SlowEcho { output_desc }, req).await,
        "ServerStream" => grpc.server_streaming(ServerStreamEcho { output_desc }, req).await,
        _ => Status::unimplemented(format!("unknown method {method_name}")).into_http(),
    })
}

struct UnaryEcho {
    output_desc: MessageDescriptor,
}

impl UnaryService<DynamicMessage> for UnaryEcho {
    type Response = DynamicMessage;
    type Future = std::future::Ready<Result<Response<Self::Response>, Status>>;

    fn call(&mut self, req: Request<DynamicMessage>) -> Self::Future {
        let text = echo_text(req.into_inner());
        std::future::ready(Ok(Response::new(response_message(&self.output_desc, &text, 0))))
    }
}

struct SlowEcho {
    output_desc: MessageDescriptor,
}

impl UnaryService<DynamicMessage> for SlowEcho {
    type Response = DynamicMessage;
    type Future = Pin<Box<dyn Future<Output = Result<Response<Self::Response>, Status>> + Send>>;

    fn call(&mut self, _req: Request<DynamicMessage>) -> Self::Future {
        let desc = self.output_desc.clone();
        Box::pin(async move {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            Ok(Response::new(response_message(&desc, "eventually", 0)))
        })
    }
}

struct ServerStreamEcho {
    output_desc: MessageDescriptor,
}

impl ServerStreamingService<DynamicMessage> for ServerStreamEcho {
    type Response = DynamicMessage;
    type ResponseStream =
        Pin<Box<dyn tokio_stream::Stream<Item = Result<DynamicMessage, Status>> + Send>>;
    type Future = std::future::Ready<Result<Response<Self::ResponseStream>, Status>>;

    fn call(&mut self, req: Request<DynamicMessage>) -> Self::Future {
        let desc = self.output_desc.clone();
        let text = echo_text(req.into_inner());
        let messages: Vec<_> = (0..3).map(|i| Ok(response_message(&desc, &text, i))).collect();
        std::future::ready(Ok(Response::new(Box::pin(tokio_stream::iter(messages)))))
    }
}

fn echo_text(msg: DynamicMessage) -> String {
    match msg.get_field_by_name("text") {
        Some(value) => match value.as_ref() {
            FieldValue::String(s) => s.clone(),
            _ => String::new(),
        },
        None => String::new(),
    }
}

/// Unused helper kept next to the server for future trailer assertions.
#[allow(dead_code)]
fn trailer_items(md: MetadataMap) -> BTreeMap<String, String> {
    let mut items = BTreeMap::new();
    for r in md.iter() {
        match r {
            tonic::metadata::KeyAndValueRef::Ascii(k, v) => {
                items.insert(k.to_string(), v.to_str().unwrap().to_string())
            }
            tonic::metadata::KeyAndValueRef::Binary(k, v) => {
                items.insert(k.to_string(), format!("{v:?}"))
            }
        };
    }
    items
}

/// Keep the `Code` import used even if error assertions change.
#[allow(dead_code)]
fn _code_assert(_c: Code) {}
