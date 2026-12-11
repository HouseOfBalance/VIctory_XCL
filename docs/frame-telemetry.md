# Đọc số liệu khung hình (F3)

Mục tiêu là phân biệt tốc độ ứng dụng gửi khung gốc, số lệnh Present thành công và dữ liệu từ hệ thống trình chiếu. Không coi hệ số nội suy, khung ghi vào hàng đợi, hoặc số lần gọi API là số khung mắt người thực sự nhìn thấy.

| F3 / CSV | Nguồn và cách hiểu |
|---|---|
| BASE / base_fps | Số lần khung gốc của ứng dụng đã tới và trở về từ lời gọi Present, chia cho thời gian thực của cửa sổ. Không đếm khung nội suy, không phải phép đo GPU hoàn tất vẽ. |
| PRESENT OK / present_ok_fps | Chỉ các lần Present trả chính xác S_OK. Phiên bị che cửa sổ có thể trả trạng thái khác; kết quả đó không được tính là thành công. |
| DXGI ID RATE | Chênh lệch PresentCount của hai lần GetFrameStatistics hợp lệ / thời gian giữa 2 lần đọc. Chỉ lấy trên swap chain native. Đây là tốc độ đếm ID DXGI, không phải phép đếm độc lập các ảnh duy nhất thực sự quét ra màn hình. |
| DLSS REPORTED | Cộng số khung SDK báo qua numFramesActuallyPresented sau mỗi lần Present rồi chia cho thời gian. Không nhân toàn bộ cửa sổ với hệ số của khung cuối, và **không** nâng số đếm 0 thành 1. |
| FSR EST | Ước tính 2× PRESENT OK khi FSR FG bật ổn định; đường hiện tại không cung cấp bộ đếm đầu ra độc lập. |
| OUTPUT N/A | Chưa đủ mẫu; truy vấn không khả dụng/disjoint; quãng đo có lỗi, trạng thái hay backend thay đổi. Không dùng lại hệ số cũ. |
| P95 / P99 / N | Phân vị nearest-rank (ms) của khoảng cách giữa hai lần Present của ứng dụng **trở về**. Trong mỗi cửa sổ khoảng một giây, giữ tối đa 512 khoảng cuối; N cho biết số mẫu thật. Đây không phải khoảng cách giữa các ảnh nội suy. |

Một lần trả về đầu tiên chỉ đặt mốc thời gian. Sau khi đổi kích thước swap chain, bộ đo bắt đầu lại. Nếu N thấp, p99 gần như chỉ là một giá trị cực đại. Log cũng có max_ms trên **mọi** khoảng trong cửa sổ; không tính p99 của cả phiên bằng cách trung bình các p99 từng cửa sổ.

**Xuất CSV / so A–B.** Giữ cùng cảnh, save, độ phân giải và driver; đo A và B với FG tắt, cache nóng/lạnh tách riêng. Chạy nhiều lần với thứ tự xen kẽ. Lấy file ở dòng “Log file” của launcher với mức INFO (nếu cần: đặt VICTORY_LOG=info). Mỗi cửa sổ hoàn chỉnh có một dòng VICTORY_FRAME_V1. Với Python 3:

    py scripts/frame_windows.py path\to\A.log -o A.csv
    py scripts/frame_windows.py path\to\B.log -o B.csv

Tên CSV phải mới. Công cụ không cài gói hay khởi động game. Khi so một đoạn, dùng tổng base_submits / tổng seconds cho FPS gốc, xem sự phân bố p95/p99 của các cửa sổ (và N), không so FSR EST với số đếm DLSS như cùng một đại lượng. Không có câu khẳng định FPS đã tăng chỉ dựa vào các con số ước tính.

Nguồn: [DXGI_FRAME_STATISTICS](https://learn.microsoft.com/windows/win32/api/dxgi/ns-dxgi-dxgi_frame_statistics), [Streamline DLSS-G, phần frame times/presented frames](https://github.com/NVIDIA-RTX/Streamline/blob/main/docs/ProgrammingGuideDLSS_G.md).
