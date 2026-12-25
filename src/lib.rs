//! bot-guard는 bot-loop에서 변경 권한 토큰을 쥐는 유일한 실행기와,
//! 에이전트 프로세스를 가두는 샌드박스 런처, 읽기 전용 도구 프록시와 그 프록시를 부르는
//! stdio MCP 서버를 담는다.
//! 기능 코드는 이슈 단위로 하위 모듈에 추가한다.

pub mod actions;
pub mod approval;
pub mod config;
pub mod exec;
pub mod mcp;
mod parse_error;
pub mod proxy;
pub mod sandbox;
mod token;
