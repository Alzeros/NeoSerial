fn main() {
    // 知识库默认接入(地址/Key)是编译期注入的:settings.rs / secret.rs 里用 option_env! 读这两个变量。
    // 声明环境变量依赖，保证修改后触发重新编译。
    println!("cargo:rerun-if-env-changed=NEOSERIAL_KB_BASE_URL");
    println!("cargo:rerun-if-env-changed=NEOSERIAL_KB_API_KEY");
}
