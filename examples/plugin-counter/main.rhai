fn init(state, config) {
    state.count = 0;
    state
}

fn on_event(state, ev) {
    if ev.type == "click" {
        if ev.id == "inc" {
            state.count += 1;
        } else if ev.id == "reset" {
            state.count = 0;
        }
    }
    state
}

fn view(state) {
    // 加载脚本时，宿主会在 init 之前用空状态构建一次界面。
    let count = state.count ?? 0;
    let controls = row(8, [button("reset", "清零"), accent_button("inc", "+1")]);
    let value = display_text(count.to_string());
    card(column(12, [value, controls]))
}
