//! 数据处理服务：帧构造（复用 `dataproc::frame`）与 GBK 批量编码。

use crate::dataproc::frame::{
    build_frame as build_frame_impl, FrameBuildError, FrameConfig, FrameResult,
};

pub fn build_frame(config: &FrameConfig) -> Result<FrameResult, FrameBuildError> {
    let mut rng = rand::rng();
    build_frame_impl(config, &mut rng)
}

pub async fn encode_gbk_texts(texts: Vec<String>) -> Result<Vec<Vec<u8>>, String> {
    tokio::task::spawn_blocking(move || {
        texts
            .iter()
            .map(|text| crate::util::codec::text_to_gbk(text))
            .collect::<Result<Vec<Vec<u8>>, String>>()
    })
    .await
    .map_err(|e| format!("GBK 编码任务执行异常: {}", e))?
}
