use super::*;
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use hyper::server::conn::http1;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use percent_encoding::percent_decode_str;
use serde_json::json;
use tower_http::services::ServeFile;

async fn web(State(s): State<Arc<Server>>, request: Request) -> Result<Response, StatusCode> {
    if !s.users.is_empty() && authenticated_user(&s, &request).is_none() {
        return Ok(challenge());
    }
    let path = percent_decode_str(request.uri().path())
        .decode_utf8()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let mut file = files::resolve(&s.root, &path)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    if file.is_dir() {
        if !path.ends_with('/') {
            let url = format!("{}/", request.uri().path());
            if url.starts_with("//") || url.contains('\\') {
                return Err(StatusCode::BAD_REQUEST);
            }
            return Ok(axum::response::Redirect::permanent(&url).into_response());
        }
        file = files::resolve(&file, "index.html")
            .await
            .map_err(|_| StatusCode::NOT_FOUND)?;
    }
    if !file.is_file() {
        return Err(StatusCode::NOT_FOUND);
    }
    let response = ServeFile::new(file)
        .try_call(request)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(response.into_response())
}

async fn api(State(s): State<Arc<Server>>, req: Request) -> Response {
    let Some(user) = authenticated_user(&s, &req) else {
        return challenge();
    };
    if s.kind == Kind::Remote {
        return remote(&s, &req);
    }
    if req.uri().path() == "/mail/control" && req.method() == "PUT" && s.writable {
        let paused = match req.uri().query() {
            Some("service=start") => false,
            Some("service=stop") => true,
            _ => return StatusCode::BAD_REQUEST.into_response(),
        };
        for server in s
            .services
            .iter()
            .filter(|server| server.name.starts_with("Smtp "))
        {
            server.paused.store(paused, Ordering::Relaxed);
        }
        return Json(json!({"code":200})).into_response();
    }
    if req.uri().path() != "/mail/message" {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(paths) = mail::messages(&s, user).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut data = vec![];
    match req.method().as_str() {
        "GET" => {
            for path in paths {
                if let Ok(meta) = tokio::fs::metadata(&path).await {
                    data.push(json!({"owner":user,"filename":path.file_name().and_then(|v|v.to_str()),"size":meta.len()}));
                }
            }
        }
        "DELETE" if s.writable => {
            let Some(name) = req.uri().query().and_then(|q| q.strip_prefix("filename=")) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            let Some(path) = paths.iter().find(|p| p.file_name() == Some(name.as_ref())) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            if tokio::fs::remove_file(path).await.is_err() {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        }
        _ => return StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
    Json(json!({"data":data})).into_response()
}

pub async fn serve(stream: TcpStream, s: Arc<Server>) -> Result<()> {
    if let Some(tls) = &s.tls {
        let accepted = timeout(Duration::from_secs(10), tls.accept(stream)).await??;
        return serve_http(accepted, s).await;
    }
    serve_http(stream, s).await
}
async fn serve_http<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static>(
    stream: T,
    s: Arc<Server>,
) -> Result<()> {
    let router = match s.kind {
        Kind::Web => Router::new().fallback(web),
        Kind::WebApi | Kind::Remote => Router::new().fallback(api),
        _ => unreachable!(),
    }
    .with_state(s);
    http1::Builder::new()
        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(router))
        .with_upgrades()
        .await?;
    Ok(())
}

fn remote(s: &Server, req: &Request) -> Response {
    if req.method() == "GET" && req.uri().path() == "/services" {
        let services = s
            .services
            .iter()
            .enumerate()
            .map(|(id, control)| {
                json!({
                    "id":id,
                    "server":control.name,
                    "paused":control.paused.load(Ordering::Relaxed),
                    "accepted":control.accepted.load(Ordering::Relaxed)
                })
            })
            .collect::<Vec<_>>();
        return Json(services).into_response();
    }
    if !s.writable || req.method() != "PUT" {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let Some(server) = req
        .uri()
        .path()
        .strip_prefix("/services/")
        .and_then(|id| id.parse::<usize>().ok())
        .and_then(|i| s.services.get(i))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let paused = match req.uri().query() {
        Some("action=pause") => true,
        Some("action=resume") => false,
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    server.paused.store(paused, Ordering::Relaxed);
    StatusCode::NO_CONTENT.into_response()
}

fn challenge() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Basic realm=\"BJD\"")],
    )
        .into_response()
}

fn authenticated_user<'a>(s: &'a Server, req: &Request) -> Option<&'a str> {
    basic_user(s, req.headers(), header::AUTHORIZATION)
}

pub fn basic_user<'a>(
    s: &'a Server,
    headers: &hyper::HeaderMap,
    field: header::HeaderName,
) -> Option<&'a str> {
    let mut values = headers.get_all(field).iter();
    let (scheme, encoded) = values.next()?.to_str().ok()?.split_once(' ')?;
    if values.next().is_some() || !scheme.eq_ignore_ascii_case("Basic") {
        return None;
    }
    let decoded = String::from_utf8(STANDARD.decode(encoded.trim_start_matches(' ')).ok()?).ok()?;
    let (user, password) = decoded.split_once(':')?;
    let (name, expected) = s.users.get_key_value(user)?;
    (password == expected).then_some(name)
}
