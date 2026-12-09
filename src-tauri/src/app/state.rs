use std::sync::Arc;

use crate::network::NetworkManager;
use crate::sharing::Sharing;

/// 全局应用状态
pub struct AppState {
    pub network: Arc<NetworkManager>,
    pub sharing: Arc<Sharing>,
}
