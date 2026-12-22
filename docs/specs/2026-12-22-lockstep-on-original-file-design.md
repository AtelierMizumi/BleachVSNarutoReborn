# Chơi mạng trên file game gốc: thiết kế và kế hoạch

- **Ngày:** 2026-12-22
- **Trạng thái:** Bản nháp, chờ duyệt
- **Thay thế:** phần "Host-Stream Fallback" trong [spec 2026-12-16](2026-12-16-bvn33-rust-p2p-design.md)

## 1. Mục tiêu

Hai người ở hai nơi chơi với nhau bằng đúng file `game.swf` họ đang có. Gameplay không khác bản gốc
vì chính code gốc đang chạy. Phần dự án làm ra chỉ là lớp bọc: đồng bộ, kết nối, phòng chơi, phím bấm.

**Không làm:**

- Không viết lại Bleach vs Naruto từ đầu, không vẽ lại hay trích xuất nhân vật, chiêu thức, map để dựng bản sao.
  Repo Revamp dừng ở đây. Nếu sau này muốn có engine riêng thì đó là một game nguyên bản với tên,
  nhân vật và hình ảnh của riêng mình.
- Không phân phối `game.swf`. Mỗi người tự cung cấp file, app chỉ so hash. Bỏ tính năng tự tải file.
- Không hứa rollback (xem mục 6).

## 2. Vì sao hai bản trước không đạt

| Bản | Cách làm | Vấn đề |
|---|---|---|
| Revamp | Viết lại luật chơi bằng Rust | Ghi chú 20/12 còn 1.302 lời gọi controller chưa map (một phần đã vá sau đó), clip gắn bằng phỏng đoán, 367 hitbox xoay bị coi là hình chữ nhật thẳng. Test chủ yếu kiểm tra cách AI tự hiểu code gốc, nên test xanh mà game vẫn sai. |
| Reborn | Chạy file gốc, stream JPEG cho khách | Gameplay đúng, nhưng khách chịu trễ hình cộng trễ phím. Lockstep bị bỏ vì hai máy lệch ở frame 30. |

Nguyên nhân lệch ở frame 30 là `flash.utils.getTimer()` trong Ruffle đọc đồng hồ thật của máy.
Đây là lỗi sửa được, không phải giới hạn của Ruffle.

## 3. Bằng chứng đã đo (22/12, một máy Linux)

Bản vá thử nghiệm: đồng hồ ảo cho `getTimer`/`getTime`, cố định trần số frame mỗi tick.

| Thử nghiệm | Kết quả |
|---|---|
| Đấu máy, cùng input, một bên bị chèn giật lag | Giống hệt tới tick 5.880 |
| 2 người (SINGLE VS PEOPLE), như trên | Giống hệt tới tick 5.100 |
| Đối chứng: đổi 40 tick phím của một bên từ tick 3.000 | Hash lệch ở mốc kiểm tra kế tiếp (3.060) |
| Thời gian mỗi tick kèm render, RTX 3050 | p50 khoảng 3 ms, p99 khoảng 8 ms (ngân sách 16,7 ms) |

Hash tính trên lệnh vẽ, chưa phải trạng thái bên trong game. Renderer rỗng không vào được trận
nên mọi test phải dùng renderer GPU.

**Chưa chứng minh:** Linux với Windows, có âm thanh thật, đủ mọi nhân vật, qua mạng thật.

## 4. Các nguồn lệch còn lại

1. **Âm thanh.** `FighterVoiceCtrler` kiểm tra vị trí phát của giọng nói trước khi gọi `Math.random()`.
   Loa hai máy lệch vài ms là chuỗi số ngẫu nhiên lệch theo. Ruffle còn chỉnh nhịp frame theo audio.
   Cách xử lý: game đọc vị trí phát từ đồng hồ ảo, loa chỉ là đầu ra.
2. **Toán học.** `sin`, `cos`, `atan2`, `pow` của Ruffle dùng thư viện hệ điều hành. Thay bằng một bản đóng gói sẵn.
3. **Cấu hình.** Chất lượng "low" đổi game sang 30 fps. Hai máy phải dùng chung cấu hình, save trong RAM, tắt chuột.
4. **Đồng hồ còn sót** ở ô nhập chữ và double-click trong Ruffle.
5. **Font.** Chữ Trung đang bị mất ở một số màn hình. Đóng gói một font CJK có giấy phép mở.

## 5. Các hướng đã cân nhắc

| Hướng | Được | Mất |
|---|---|---|
| **A. Lockstep trên file gốc (đề xuất)** | Gameplay gốc, hai bên tự render nên nét, chỉ gửi phím | Có input delay; mỗi người cần file game |
| B. Giữ Host-Stream | Khách không cần file | Khách trễ hơn chủ phòng, hình nén |
| C. Rollback trên file gốc | Cảm giác tốt nhất khi ping cao | Phải chụp và khôi phục toàn bộ bộ nhớ Ruffle, chưa ai chứng minh được |

## 6. Lockstep và rollback

Delay tính theo tick 16,7 ms: ping 30 ms cần khoảng 2 tick, 60 ms khoảng 3 tick, 100 ms khoảng 4–5 tick
(ước tính, sẽ đo lại ở cổng G2). Trong nước chơi tốt; ping trên 120 ms sẽ thấy nặng tay.

Rollback là một đợt nghiên cứu riêng sau G4. Hướng thử: đặt toàn bộ heap của Ruffle vào một vùng nhớ
chụp được. Điều kiện để đi tiếp: chụp + khôi phục + chạy lại 3 tick dưới 16 ms ở p99.

## 7. Các giai đoạn, mỗi giai đoạn có cổng đạt/không đạt

**G0. Nền đồng bộ.** Tách bản vá Ruffle thành fork ghim phiên bản; xử lý năm nguồn lệch ở mục 4.
*Đạt khi:* 10 phút trận 2 người, âm thanh bật, một bên giật lag, hash giống nhau; đối chứng phải lệch.

**G1. Linux với Windows.** Chạy cùng một replay trên hai máy thật (Wine không tính).
*Đạt khi:* hash giống nhau toàn bộ. *Không đạt:* dừng, tìm phép tính lệch trước khi làm tiếp bất cứ thứ gì.

**G2. Lockstep qua mạng.** Lấy lại `LockstepSession` từ commit `972fd7e`, dùng tiếp lớp kết nối iroh.
Tự chọn delay theo ping. *Đạt khi:* 30 phút ở ping giả lập 80 ms, mất gói 2%, không desync.

**G3. Quét toàn bộ nhân vật.** Robot chơi từng nhân vật, trợ thủ và map, bắt lỗi AVM2 và phần Ruffle chưa hỗ trợ.
*Đạt khi:* không lỗi script; ảnh đại diện từng nhân vật được bạn xem duyệt.

**G4. Trải nghiệm phòng chơi.** Menu gốc của game giữ nguyên. Chỉ thiết kế phần mới: tạo phòng, nhập mã,
trạng thái kết nối, đấu lại, mất kết nối. *Đạt khi:* vào trận, đấu lại và về phòng chỉ bằng bàn phím hoặc tay cầm.

**G5. Nền tảng khác.** macOS, rồi Android, rồi trình duyệt. Mỗi nền tảng phải qua lại G1.

## 8. Chống "AI bịa"

- **Replay là chuẩn.** Mỗi trận là seed + chuỗi phím. Lỗi nào cũng thành một replay tái hiện được.
- **Mọi test đồng bộ có đối chứng.** Test không lệch khi đổi input thì bị coi là hỏng.
- **Không sửa gameplay.** Bất kỳ thay đổi nào chạm vào luật chơi đều bị từ chối, vì luật nằm trong file gốc.
- **Hash cả trạng thái game** (máu, vị trí, RNG) chứ không chỉ lệnh vẽ, bổ sung ở G0.

## 9. Góp ý của bạn được giải quyết ra sao

| Góp ý | Xử lý |
|---|---|
| Behavior, chiêu thức, sprite, hiệu ứng sai | Code và hình gốc tự chạy |
| Lỗi di chuyển trên không, damage sai | Như trên |
| Hàng rào che map | Trong bản gốc hàng rào nằm sau nhân vật (đã thấy trong ảnh chụp) |
| Điều hướng sau trận | Luồng gốc của game; phần đấu lại online ở G4 |
| UI xấu | Bỏ UI tự chế của Revamp; chỉ thiết kế lớp online |
| Extraction thiếu | Không còn bước extraction |

## 10. Việc đầu tiên

Reborn đang có khoảng 2.500 dòng chưa commit và Revamp 76 mục chưa commit. Cần sao lưu cả hai trước G0.
Bản vá và chương trình thử nghiệm: thư mục artifact `BleachVSNarutoReborn/2026-12/spike`.
