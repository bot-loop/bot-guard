//! 액션별 확인, 호출, 되읽기의 자리. 운영용 구현은 허용 목록(#4)과 핸들러 이슈가 채운다.

use crate::approval::Approval;

/// 오류 문자열에 토큰, 요청 헤더, 첨부 내용을 넣지 않는다. 저장소에 남는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecuteError {
    /// 적용되지 않은 것이 확실할 때만: 요청을 보내기 전 실패, 대상이 명시적으로 거부(408을 뺀 4xx).
    NotApplied(String),
    /// 그 밖의 전부: 시간 초과, 연결 끊김, 408, 5xx, 응답 해석 실패.
    Unclear(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    Applied {
        external_ref: String,
    },
    Absent,
    Mismatch {
        external_ref: String,
        detail: String,
    },
    Undetermined(String),
    /// 이 액션은 대상을 다시 읽는 방법이 아직 없음.
    NoReader,
}

pub trait Handler: Send + Sync {
    /// 읽기만 한다. 바깥 시스템을 바꾸지 않는다.
    fn check(&self, approval: &Approval) -> Result<(), String>;
    /// 바깥 시스템을 바꾸는 호출. 스스로 재시도하지 않는다. 시간 제한을 반드시 둔다.
    /// 죽은 프로세스는 응답을 잃으므로 `proposal_id`를 대상에 남겨 되읽기 때 찾을 수 있게 한다.
    fn execute(&self, approval: &Approval) -> Result<(), ExecuteError>;
    /// 읽기만 한다. 재시작 뒤 새 프로세스에서 승인 내용만으로 답할 수 있어야 한다.
    fn readback(&self, approval: &Approval) -> Observation;
    /// 호출 뒤 이만큼 지나야 `Absent`를 실패로 확정한다. 0 이상.
    /// 호출 직전 시각부터 재므로 `execute`의 시간 제한보다 길게 둔다.
    fn settle_secs(&self) -> i64;
}

pub trait Resolver: Send + Sync {
    /// 허용 목록 검사. 거부하면 고정 코드를 돌려준다.
    fn for_execute(&self, approval: &Approval) -> Result<&dyn Handler, String>;
    /// 되읽기용. 허용 목록에서 빠진 버전이라도 핸들러가 남아 있으면 돌려준다.
    fn for_readback(&self, approval: &Approval) -> Option<&dyn Handler>;
}
