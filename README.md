# ant

**Ant 是给 Godot 游戏用的权威通信层。** Godot 客户端用 TCP + TLS 直连独立服务端，支持二进制请求、应答和定向推送。Ant 负责传消息；身份、权限、状态与重试规则由服务端和游戏宿主定义。

## 安装

从 [GitHub Releases](https://github.com/conganeordo/ant/releases) 下载接入包，按 [接入包指南](docs/PACKAGE.md) 在空工程试装。也可以直接从源码接入：

- **Godot 4.8：** 把 [`addons/authoritative_link/`](addons/authoritative_link/) 拷到工程的 `addons/`。将 `AuthorityLink` 加入节点树，收到 `ready_for_requests` 后再调用 `request()`。
- **Rust：** 把 [`rust/`](rust/) 放在宿主可以引用的位置。Cargo 包名为 `ant`，Rust 导入名为 `godot_game_gateway`。

```toml
[dependencies]
godot_game_gateway = { package = "ant", path = "../ant/rust" }
```

按你的目录调整相对路径。服务端示例见 [Rust Echo](rust/examples/echo.rs)，客户端示例见 [Godot Echo](examples/echo-godot/echo.gd)。

## 跑一下

在仓库根目录，准备好 Godot 4.8、Rust 和 PowerShell：

```powershell
./tools/Test-Standalone.ps1 -Godot "/path/to/godot"
```

脚本会启动本机 Echo，再用独立 Godot 工程连接它。开发证书只用于本机演示，正式环境要使用自己的 TLS 证书。

- [接入指南](docs/INTEGRATION.md)：连接、授权、推送和断线怎么处理。
- [线协议 v1](docs/PROTOCOL.md)：消息分帧、版本、请求 ID。
- [测试](docs/TESTING.md)：无头互通、Rust 测试和弱网检查。

[MIT 许可证](LICENSE) · [第三方依赖](THIRD_PARTY.md)
