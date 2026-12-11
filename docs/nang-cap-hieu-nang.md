# VIctory XCL: ba thay đổi hiệu năng

Bản này dành cho **Windows x64 + Direct3D 12**. F3 được nâng cấp ngay khi dùng bản vừa biên dịch. Hai thử nghiệm hàng đợi và texture đều **tắt mặc định**: không có kết quả benchmark trên GPU thật để coi chúng là nhanh hơn.

| Hạng mục | Trước | Bản này |
|---|---|---|
| F3 | Chủ yếu báo trung bình; số khung hiện có thể suy từ một hệ số cuối kỳ. | Tách BASE, PRESENT OK và dữ liệu đầu ra theo nguồn; xuất p95/p99 theo từng cửa sổ, số mẫu và CSV. FSR EST là **ước tính**, không phải số khung thật của màn hình. |
| Hàng đợi CPU → GPU | Khi xử lý lượt gửi, luồng gửi quét các khai báo vùng shader có thể ghi rồi gom và bỏ trùng. | Nếu bật, một worker thử gom **chỉ thông tin mô tả** của tối đa một lô đã đóng. Lúc đến lượt, dùng kết quả sẵn sàng hoặc quét ngay theo cách cũ, không chờ. Không gửi lệnh D3D trước, không đọc dữ liệu tài nguyên tương lai, không đảo barrier/fence/present. |
| Texture | Đã lưu và dùng lại mip lớn. Hàng đợi job không giới hạn; bộ nhớ giữ blob nhắm mức 4 GiB và chưa có quota đĩa. | Đặt trước ngân sách byte trước khi nhân bản dữ liệu; ưu tiên texture vừa thiếu, giới hạn RAM và đĩa, loại bản ít dùng. Chỉ quản lý vùng v2 của cache; dữ liệu cũ không bị xóa. |

## 1. Biên dịch đúng bản

Giải nén **gói source**, mở PowerShell tại thư mục có Cargo.toml. Dùng Rust 1.98.1 theo rust-toolchain.toml, Visual Studio Build Tools (Desktop development with C++ cho x64, gồm MSVC và Windows SDK). Có thể dùng gói patch **thay cho**, không dùng chồng lên, gói source: tại thư mục gốc của bản ZIP ban đầu, chạy `git apply --check <đường-dẫn-patch>`, rồi `git apply <đường-dẫn-patch>`.

    cargo build --locked --profile diag -p victory --features diagnostics
    .\target\diag\victory.exe play --help

Dùng chính EXE vừa build cho các lượt đo. **Không bấm Launch-VIctory.cmd** để thử bản này: launcher có thể tải bản dựng trước của upstream thay vì chạy source đã sửa. Gói này không kèm EXE, trò chơi hay driver. Chỉ dùng bản game hợp pháp của bạn.

## 2. Thử từng thay đổi

Thay đường dẫn ví dụ bằng thư mục của bạn. Mọi lượt giữ cùng driver, cảnh/save, preset, độ phân giải và FPS cap. Tắt cả hai bộ tạo khung hình để so FPS gốc. Dùng một tên/đường dẫn log riêng cho từng lượt; launcher in ra vị trí log.

    $exe = ".\target\diag\victory.exe"
    $game = "D:\Games\MyGame"
    & $exe play $game --no-framegen --no-framegen-ready --set VICTORY_SUBMIT_LOOKAHEAD=0 --set VICTORY_TEXTURE_STORE=0
    & $exe play $game --no-framegen --no-framegen-ready --set VICTORY_SUBMIT_LOOKAHEAD=1 --set VICTORY_TEXTURE_STORE=0
    & $exe play $game --no-framegen --no-framegen-ready --set VICTORY_SUBMIT_LOOKAHEAD=0 --set "VICTORY_TEXTURE_STORE=D:\VIctoryCacheTest"

- **F3:** xem BASE (khung ứng dụng đi qua Present), PRESENT OK (API báo S_OK), p95/p99 (ms) và N. Nếu có FG, tên nguồn cho biết số là DXGI ID RATE, DLSS REPORTED hay FSR EST; N/A là thiếu số liệu. Không nguồn nào tự chứng minh số ảnh độc nhất màn hình đã quét. Xuất CSV: `py scripts/frame_windows.py A.log -o A.csv`. Xem [cách đọc đầy đủ](frame-telemetry.md).
- **Hàng đợi:** bật với `VICTORY_SUBMIT_LOOKAHEAD=1`. Chỉ thử lô có tối đa 64 list, 128–16.384 bước và không quá 8.192 khai báo. Không thử lô quá nhỏ/lớn; nếu worker bận hoặc muộn vẫn dùng cách cũ. Việc chụp metadata cũng tốn CPU nên có thể không lợi. So lượt thứ nhất với thứ hai; dùng `=0` để hoàn nguyên.
- **Texture:** cấu hình `VICTORY_TEXTURE_STORE` là **đường dẫn thư mục**, không phải `1`. Mặc định ngân sách queue/RAM/đĩa là 256/512/8192 MiB. Ví dụ giảm đĩa: thêm `--set VICTORY_TEXTURE_DISK_MIB=2048`. Lượt đầu là lạnh, chạy lại với cùng đường dẫn để đo nóng. So pop-in ở đúng chỗ camera quay lại, không chỉ nhìn FPS. Dùng `VICTORY_TEXTURE_STORE=0` để tắt; không cần xóa cache cũ. Xem [quy tắc ngân sách, giới hạn và an toàn dữ liệu](texture-store.md).

**Quy trình A/B đề nghị, không phải số đã đo:** Đo 60–120 giây sau warm-up cho cùng một đường đi; lặp ít nhất ba cặp, xen kẽ A/B rồi B/A. Dùng tổng base_submits chia tổng seconds, so phân bố p95/p99 theo cửa sổ, xem N và mức dao động giữa lượt. Không trung bình các p99 để suy ra p99 cả phiên. Nếu chênh nhỏ hơn dao động, hoặc có tụt khung/lỗi hình/texture, giữ đường cũ. Chỉ thử bật cả hai sau khi đã đo riêng từng mục.

## 3. Đã kiểm tra đến đâu?

- Dùng Rust 1.98.1 và Cargo.lock gốc. Bản gộp đã qua `cargo check --workspace --all-targets --locked --target x86_64-pc-windows-msvc --features victory/diagnostics,blake3/pure`. Cũng đã qua cùng lệnh với `--features blake3/pure` (không bật diagnostics). Đây là kiểm tra kiểu và API cho Windows, không phải link hoặc chạy Windows. `blake3/pure` chỉ dùng lúc kiểm tra vì máy cloud không có assembler MSVC; manifest phát hành giữ nguyên.
- 16 test Rust độc lập đã chạy, không dùng game: telemetry 4, queue 4, policy cache 8. Chúng kiểm tra phân vị / nguồn số liệu, giới hạn một lô / thứ tự khai báo khi trùng và ghép list, ưu tiên job / ngân sách / phát hiện bản hỏng / không xóa dữ liệu ngoài. Test xuyên tiến trình riêng với mẫu mip 512×512 cũng đã xác nhận ghi, đọc lại đúng byte và eviction khi đặt quota 2 MiB. Không phải một bộ kiểm thử D3D12 hoàn chỉnh.
- Có thể chạy lại fixture policy bằng `cargo test -p victory-gpu --test texture_store_policy` trên Windows; hai nhóm còn lại là unit test của thư viện trên Windows: `cargo test -p victory-gpu --lib host::cadence::tests` và `cargo test -p victory-gpu --lib host::decl_plan::tests`. Trên Linux/macOS dùng `rustc --edition=2024 --test crates/victory-gpu/tests/<tên>.rs -o <tệp-test>` rồi chạy tệp test; tên là `frame_windows`, `submit_lookahead`, `texture_store_policy`. Toàn thư viện không build native Linux do các phần list/resource của dự án gốc phụ thuộc Windows.
- **Chưa kiểm tra trên GPU thật**: FPS, frame pacing, hàng đợi D3D12, hiển thị F3, chất lượng texture, mức dùng VRAM của game. Bản này không hứa một mức FPS, không đổi preset GPU và không sửa logic ngoài ba mục trên.
