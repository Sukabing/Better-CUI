//! Wan InfiniteTalk 的第二路音频和两个遮罩属于 mode 的可选数据输入。
//! 切换说话人数时，控件值数组始终不包含这三个端口。
use super::*;

pub(crate) const CLASS: &str = "WanInfiniteTalkToVideo";
const AUDIO: &str = "mode.audio_encoder_output_2";
const FIRST: &str = "mode.mask_1";
const SECOND: &str = "mode.mask_2";
const PORTS: [(&str, &str); 3] = [
    (AUDIO, "AUDIO_ENCODER_OUTPUT"),
    (FIRST, "MASK"),
    (SECOND, "MASK"),
];

/// 只有已核对的两种模式和三个数据口都存在时才接管。旧目录或同名插件
/// 可以有自己的 mode，不能据此删除原画布中恰好同名的端口。
pub(super) fn schema(meta: &V) -> bool {
    let mode = prompt::spec(meta, "mode");
    let opts = prompt::options(mode);
    mode[0] == TYPE
        && opts.iter().any(|o| o["key"] == "single_speaker")
        && opts.iter().any(|o| {
            o["key"] == "two_speakers"
                && PORTS.iter().all(|&(name, kind)| {
                    o["inputs"]["optional"][name.trim_start_matches("mode.")][0] == kind
                })
        })
}

pub(super) fn port(name: &str) -> bool {
    PORTS.iter().any(|&(key, _)| key == name)
}

/// LiteGraph 在 mode 后插入第二路音频和两个遮罩，随后才是宽高等控件。
/// 重用原插槽而不覆盖 label、link 等保存数据。缺少的槽位由后端声明补足。
pub(super) fn arrange_ports(ports: &mut Vec<V>, mapping: &mut [Option<usize>]) {
    for (name, kind) in PORTS {
        if !ports.iter().any(|p| p["name"] == name) {
            ports.push(json!({"name":name,"type":kind,"link":null}));
        }
    }
    arrange(ports, mapping, |p| match text(&p["name"]) {
        "mode" => 1,
        AUDIO => 2,
        FIRST => 3,
        SECOND => 4,
        _ if p["widget"].is_object() => 5,
        _ => 0,
    });
}

/// 与 nodes_wan.py 的执行检查一致。第二路音频要求两个遮罩，两个遮罩
/// 又要求第二路音频。只选择双人模式或只接一个遮罩不触发这两种错误。
pub(crate) fn missing(meta: &V, input: &V) -> Option<&'static str> {
    if input["mode"] != "two_speakers" || !schema(meta) {
        return None;
    }
    if !input[AUDIO].is_null() {
        [FIRST, SECOND].into_iter().find(|&k| input[k].is_null())
    } else {
        (!input[FIRST].is_null() && !input[SECOND].is_null()).then_some(AUDIO)
    }
}

#[cfg(test)]
mod tests;
