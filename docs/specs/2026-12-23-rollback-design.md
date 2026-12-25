# Rollback cho chơi mạng trên file game gốc

- **Trạng thái:** Không duyệt (2026-12-23). Người dùng không muốn tua lại; thay bằng độ trễ phím tự chỉnh, xem mục 12 của thiết kế lockstep. Giữ lại làm tư liệu.
- **Nối tiếp:** [thiết kế lockstep](2026-12-22-lockstep-on-original-file-design.md). Phần chạy `game.swf` gốc, đồng bộ và phòng chơi giữ nguyên.

## 1. Vì sao

Lockstep luôn khớp, nhưng phím đối thủ đến muộn thì cả hai cùng khựng. Trong bài thử 30 phút có lần chờ 16 nhịp (0,27 giây). Người chơi có máy đủ 60 fps; vấn đề chính là **mạng dao động mạnh**. Vì vậy mạng giật là trường hợp thiết kế chính, máy yếu là phụ.

## 2. Mục tiêu

- Trễ phím cố định 3 nhịp (50 ms), mạng dao động không làm phím nặng thêm.
- Phím đến muộn trong vòng 7 nhịp (117 ms) thì game chạy tiếp, không khựng. Cộng trễ phím, chịu được khoảng 10 nhịp (167 ms) một chiều.
- Kết quả hai máy vẫn giống hệt nhau.

**Không làm:** che giấu mất mạng dài hơn khoảng 167 ms (vẫn phải dừng chờ); giúp máy không chạy nổi 60 fps; ghép trận qua server; macOS, Android, trình duyệt.

**Coi là hỏng** nếu: hết khựng nhưng phím nặng, nhân vật nhảy vị trí liên tục, hoặc tiếng bị lặp.

## 3. Các hướng đã cân nhắc

| Hướng | Được | Mất |
|---|---|---|
| **Rollback (chọn)** | Phím nhạy, chịu mạng giật | Khó; phải lưu và khôi phục bộ nhớ game |
| Lockstep tự chỉnh độ trễ | Dễ, chắc | Wi-Fi dở cần trễ khoảng 8 nhịp (133 ms), phím nặng |
| Lưu trạng thái ở mức đối tượng Ruffle | Không phụ thuộc hệ điều hành | Phải viết cho mọi loại đối tượng; Ruffle chưa có (yêu cầu mở từ 2020) |

Người dùng chọn hướng này sau khi biết vấn đề chính là mạng giật.

## 4. Bằng chứng từ bản thử

Bản thử (Linux, đã cất ngoài repo) tua lại giữa trận trên game thật, với phím đoán sai có chủ ý:

| | Tua 4 nhịp | Tua 7 nhịp |
|---|---|---|
| Số lần tua / điểm so sánh lệch | 198 / 0 | 99 / 0 |
| Thời gian thường gặp (p50) | 11,8 ms | 15,9 ms |
| p95 | 17,7 ms | 24,8 ms |
| p99 | 20,8 ms | 28,8 ms |
| Khi trúng lần dọn bộ nhớ | ~71 ms | ~74 ms |

Thời gian là CPU của luồng game khi máy rảnh, gồm khôi phục, tính lại, lưu mốc và vẽ một hình. Bốn lần tua trúng dọn bộ nhớ ở mỗi bài không nằm trong các dòng p50–p99. Tua 8 nhịp cũng khớp (99 lần). Đối chứng không tua lại thì lệch ngay.

Một nhịp đụng khoảng 1.550 trang nhớ (6 MB). Trong ba mẫu đo, hai mẫu chỉ đổi khoảng 20 KB, một mẫu 610 KB. Đây là chỗ tối ưu chính.

## 5. Cách hoạt động

1. Mỗi nhịp dùng phím thật của mình và phím đối thủ. Chưa có thì **đoán đối thủ vẫn giữ phím cũ**.
2. Phím thật đến và khác phím đoán: khôi phục mốc chắc chắn gần nhất, tính lại tới hiện tại, chỉ vẽ hình cuối.
3. Đoán quá 7 nhịp thì dừng chờ.
4. Chỉ so dấu vân tay ở các nhịp đã có đủ phím thật.

### Bộ nhớ
- Mọi thứ thuộc mô phỏng nằm trong một vùng nhớ riêng, địa chỉ cố định. Chỉ giữ **một mốc** ở nhịp chắc chắn, không lưu trong lúc tính lại.
- Linux dùng `userfaultfd` kiểu bất đồng bộ và `PAGEMAP_SCAN` (kernel 6.7 trở lên). Windows dùng `MEM_WRITE_WATCH` và `GetWriteWatch`. Hệ không hỗ trợ thì chạy lockstep như hiện nay.
- Card đồ họa và âm thanh nằm ngoài vùng này. Mô phỏng chỉ giữ số hiệu ảnh; ảnh chỉ bị xóa khi nhịp xóa nó đã chắc chắn.
- Dọn rác phải chia nhỏ hoặc chỉ chạy ở nhịp chắc chắn, vào cùng nhịp trên cả hai máy.

### Âm thanh
Tiếng phát ngay ở nhịp đoán. Khi tính lại: tiếng đã phát đúng nhịp thì không phát lại, tiếng hóa ra không có thì tắt nhanh dần.

### Mạng
- Mỗi gói mang mọi phím đối thủ chưa xác nhận (hiện chỉ mang cố định 17 nhịp), kèm số nhịp đã nhận. Gửi mỗi nhịp, kể cả khi đang chờ.
- Hàng đợi gửi thật ngắn, để gói cũ không chen trước gói mới sau một quãng nghẽn.
- Hai đồng hồ lệch nhau thì chỉnh tốc độ khoảng 1% thay vì dừng hẳn.
- Bảng F1 hiện: ping, số nhịp tua, số lần khựng, và bên nào gây khựng.

## 6. Các cổng

| Cổng | Đạt khi |
|---|---|
| R1 Tốc độ | Tua 4 nhịp: p99 ≤ 16,7 ms. Tua 7 nhịp: p95 ≤ 16,7 ms. Tính cả nhịp dọn bộ nhớ, đo khi máy rảnh |
| R2 Đúng | 10 phút, tua ngẫu nhiên 1–7 nhịp, mọi nhân vật và trợ thủ: không lệch, bộ nhớ không phình dần; bài đối chứng phải lệch |
| R3 Mạng | Hai tiến trình qua bộ giả lập, đạt bảng dưới |
| R4 Tiếng và hình | Không lặp tiếng; người dùng chơi thử và chấp nhận |
| R5 Windows | R1 và R2 trên Windows thật, rồi Linux đấu Windows |

R1 trượt mức 7 nhịp nhưng đạt mức 4 thì dùng cửa sổ 4 và trễ phím tối đa 5, báo lại trước khi đi tiếp. Trượt mức 4 thì dừng và chuyển sang lockstep tự chỉnh độ trễ.

| Mạng giả lập (một chiều) | Khựng tối đa (≥ 5 nhịp) |
|---|---|
| Wi-Fi nhà: 20 ms ± 8, mất 1% | 0 lần mỗi 5 phút |
| Wi-Fi dở: 30 ms ± 15, mất 3%, đứng 150 ms mỗi 20 giây | 2 lần mỗi phút |
| Di động: 40 ms ± 15, mất 1%, đứng 200 ms mỗi 30 giây | 3 lần mỗi phút |
| Đường dài: 85 ms ± 3 | 0 lần mỗi 5 phút |

Bộ giả lập phải **giữ gói rồi thả một loạt** như Wi-Fi thật, không chỉ thêm trễ ngẫu nhiên. Các mức này do tôi đề xuất từ mô phỏng, có thể chỉnh sau trận thật.

## 7. Rủi ro

- Thư viện đồ họa giữ con trỏ vào vùng bị tua: gây crash, bản thử đã gặp hai lần.
- Biến toàn cục khởi tạo lần đầu trong lúc đoán sẽ hỏng sau khi tua; phải khởi tạo sẵn.
- `GetWriteWatch` chưa đo trên Windows x64 thật.
- Đi qua relay thì mất gói biến thành trễ dài, rollback giúp ít hơn.

## 8. Để người làm quyết định

Cách chia cỡ khối nhớ, cách giảm số trang bị đụng, cách chia nhỏ việc dọn rác, thời gian tắt dần của tiếng, công thức chỉnh tốc độ 1%.
