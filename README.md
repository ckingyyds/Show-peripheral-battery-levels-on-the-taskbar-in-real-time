# BatteryTray — 极致轻量 Windows 外设实时状态托盘

专为 **狼蛛（AULA）**、**迈从（MCHOSE）** 及通用蓝牙/无线/有线外设打造的原生 Windows 系统托盘电量与连接状态监控小工具。

## 特性亮点
- **极致轻量**：纯 Rust + 原生 Win32 API / GDI+ 实现，无任何 WebView / 运行时依赖，单一独立可执行文件（约 **485 KB**），常驻私有内存 **< 5 MB**，静默时 CPU 占用 **0%**。
- **多连接模式识别**：
  - **蓝牙模式（BLE / Classic）**：原生支持 SetupAPI `DEVPKEY_Device_BatteryLevel` 与 WinRT Bluetooth GATT 电池服务（`0x180F`）。
  - **标准 HID 模式**：只读解析 HID Power / Battery System（`0x84` / `0x85` / `0x06:0x20`）Feature 报表。
  - **可扩展厂商私有 HID 协议（`VendorHidProvider`）**：通过外置 [protocols.json](file:///d:/桌面/小问题/外设实时显示状态/protocols.json) 按 `VID + PID + Interface + UsagePage + Usage` 精准匹配，免重编译热重载。
  - **有线 / 2.4G / 休眠区分**：自动识别 2.4G 接收器与 USB 有线直连；无线外设休眠无响应时自动标记为 **“休眠”** 并保留上次有效电量百分比。
- **硬件安全与驱动防冲突**：
  - 全程强制 `FILE_SHARE_READ | FILE_SHARE_WRITE` 共享句柄，仅在轮询瞬间毫秒级通信后立即释放句柄，与 **迈从 M HUB / 狼蛛官方驱动 / WebHID 网页驱动** 完美共存。
  - **严禁盲目探测**：仅对 `protocols.json` 中显式匹配且 `enabled: true` 的已验证设备规则发送查询，绝不向未知 HID 接口写入任何探测字节。
- **Win11 原生悬浮卡片 UI**：
  - 托盘图标按当前最低电量设备动态变色（翠绿正常 / 琥珀中等 / 红色低电量预警 / 天蓝充电闪电）。
  - 鼠标悬停平滑弹出无边框分层悬浮卡片（自动跟随 Windows 11 深色 / 浅色主题），离开自动隐藏。

---

## 快速使用
1. 双击运行 `BatteryTray.exe`，程序将自动常驻右下角系统托盘（若被折叠可拖出到任务栏常显区域）。
2. **鼠标悬停 / 左键点击** 托盘电池图标：平滑弹出外设实时状态悬浮卡片。
3. **右键点击** 托盘图标：
   - **立即刷新电量**：立刻触发一次后台采集。
   - **重命名外设 ▸**：鼠标移上去展开当前所有已连接外设列表，点击任意设备即可弹出改名输入框（支持直接回车保存、一键**恢复默认**，改名自动持久化到 `protocols.json` 的 `custom_names` 中，换 USB 接口也不会丢）。
   - **开机自启动**：一键切换当前用户注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 自启状态。
   - **导出外设 HID 诊断报告**：只读扫描所有蓝牙与 USB/HID 接口信息，生成 `hid_report.txt` 并自动打开。
   - **重载协议配置 (`protocols.json`)**：修改 `protocols.json` 后免重启热更新协议规则与轮询间隔。
   - **退出程序**：清理托盘图标并安全退出。

---

## 免重编译接入新外设 (`protocols.json` 配置说明)

1. 右键托盘图标 → 点击 **“导出外设 HID 诊断报告”**，在自动打开的 `hid_report.txt` 中找到目标设备带有 `★ [厂商私有协议接口候选]`（UsagePage `0xFF00`–`0xFFFF`）的接口条目，记录其 `VID`、`PID`、`Interface (MI_xx)`、`UsagePage`、`Usage` 和 `Report 长度`。
2. 编辑同目录下的 `protocols.json`，在 `rules` 数组中新增规则：

| 字段 | 说明 |
| --- | --- |
| `name` | 规则说明名称 |
| `enabled` | `true` 启用主动查询；`false` 禁用 |
| `vid` / `pid` | 十六进制厂商/产品 ID，如 `"0x5253"`、`"0x1021"` |
| `usage_page` / `usage` | 目标私有接口，如 `"0xFF01"`、`"0x0001"` |
| `interface` | 可选 USB 接口号（对应 `MI_01` 填 `1`，`MI_02` 填 `2`） |
| `product_contains` | 可选 USB `ProductString` 子串校验（共用公版 VID/PID 时的安全门禁） |
| `device_type` | `"mouse"` / `"keyboard"` / `"headset"` / `"gamepad"` |
| `display_name` | 可选自定义卡片显示名称 |
| `method` | `"get_feature"`（纯只读 Feature）、`"set_get_feature"`（SetFeature → GetFeature）、`"write_read"`（Output → Input Overlapped）、`"set_feature_read_input"` |
| `report_id` / `request_hex` | 报表 ID 与请求字节序列（如 `"13 4A 01"`） |
| `frame_length` / `pad_byte` | 逻辑帧长度与填充字节（如 `"0x00"` 或 `"0xFF"`），底层自动适配 Windows `HIDP_CAPS` 缓冲区大小 |
| `checksum` | 可选末尾校验位自动计算：`"sum8"`（累加和低 8 位）或 `"xor8"`（异或校验） |
| `response_xor` / `response_xor_start` | 可选响应报文按位异或解码（如迈从 V2 协议从偏移 `2` 起异或 `"0xFF"`） |
| `response_match` | 响应帧头特征校验数组 `[{ "offset": 0, "value": "0x13" }]` |
| `battery_offset` | 解码后电量百分比所在的字节偏移 |
| `zero_means_sleeping` | 为 `true` 时，电量返回 `0` 视为无线设备休眠并保留上次有效电量 |
| `charging` | 充电标志位解析：`offset`、`shift`、`mask`、`charging_values`、`full_values` |

3. 保存 `protocols.json` 后，右键托盘图标 → 点击 **“重载协议配置”** 即可立即生效。
