# Hướng dẫn kết nối trực tiếp (LAN & Tailscale)

Tài liệu này hướng dẫn cách thiết lập chơi đối kháng **Bleach vs Naruto 3.3 Reborn** ở độ trễ thấp nhất (~10–30 ms trong nước) khi hai máy khó đục lỗ NAT trực tiếp hoặc đang bị đi vòng qua relay quốc tế.

## Khi nào nên dùng chế độ nào?

| Chế độ | Khi nào dùng | Có cần cài thêm phần mềm? |
|---|---|---|
| **Mặc định** (tắt *Chỉ nối thẳng*) | Chơi qua Internet thông thường. `iroh` dùng relay chỉ để mai mối lúc đầu, sau đó tự chuyển sang nối thẳng UDP nếu NAT cho phép. | Không |
| **Chỉ nối thẳng — LAN / Tailscale** | Hai máy ở cùng Wi-Fi/router, **hoặc** mạng nhà/4G chặn đục lỗ khiến ping bị đẩy qua relay (> 70 ms). | Không (nếu cùng LAN) / Có: Tailscale miễn phí (nếu khác mạng) |

> **Lưu ý:** Trong trận, bấm **F2** để xem HUD góc dưới: nếu hiện `(Thẳng)` / `(Direct)` là hai máy đã nối trực tiếp; nếu hiện `(Trung chuyển)` / `(Relay)` là đang đi vòng qua máy chủ trung chuyển.

---

## Cách 1: Chơi qua mạng xa bằng Tailscale (chuẩn cho 2 người, khác tài khoản)

Tailscale tạo một mạng LAN ảo riêng tư và miễn phí (gói Personal Free). Hai người **không cần dùng chung tài khoản** — chỉ cần **Share** một máy cho người kia.

### Bước 1 — Cài Tailscale trên cả 2 máy (chỉ làm 1 lần)

- **Windows 10/11:** Tải bản cài tại https://tailscale.com/download/windows, cài đặt rồi đăng nhập (Google / GitHub / email riêng).
- **Linux (Ubuntu / Debian):**
  ```bash
  curl -fsSL https://tailscale.com/install.sh | sh
  sudo tailscale up
  ```
- **Linux (Arch / CachyOS):**
  ```bash
  sudo pacman -S --needed tailscale
  sudo systemctl enable --now tailscaled
  sudo tailscale up
  ```

Kiểm tra máy đã có IP Tailscale (`100.x.y.z`):
```bash
tailscale ip -4
```

### Bước 2 — Kết nối 2 người bằng *Share machine* (chỉ làm 1 lần)

1. **Một người (ví dụ Host)** mở trang quản trị: https://login.tailscale.com/admin/machines
2. Ở dòng tên máy tính của mình, bấm nút **`...`** → chọn **Share…**
3. Bấm **Copy share link** (hoặc nhập email bạn bè) rồi gửi qua Zalo / Discord / Messenger.
4. **Người kia** mở link mời và bấm **Accept**.
5. Sau khi chấp nhận, hai máy nhìn thấy nhau như đang cắm chung một switch LAN.

*(Tùy chọn)* Kiểm tra nhanh từ máy Guest xem đã đi thẳng chưa (thay `<IP-Tailscale-của-Host>` bằng dãy `100.x.y.z`):
```bash
tailscale ping <IP-Tailscale-của-Host>
```
Nếu thấy dòng trả về `pong ... via <IP:port>` (không phải `via DERP(...)`) thì hai máy đã nối trực tiếp hoàn toàn.

### Bước 3 — Bật chế độ *Chỉ nối thẳng* và vào trận

1. **Host (P1):**
   - Mở game → bấm **F1** → tab **Cài đặt**.
   - Tích chọn **Chỉ nối thẳng — LAN / Tailscale**.
   - Quay lại tab **Chơi mạng** → **Tạo phòng**.
   - Kiểm tra hộp thông báo xanh: **`Đã thấy Tailscale (100.x.y.z). Chế độ Chỉ nối thẳng sẵn sàng`**.
   - Bấm **Sao chép lời mời** và gửi cho bạn bè.
2. **Guest (P2):**
   - Sao chép cả tin nhắn mời → mở game → bấm **F1** → **Dán lời mời và vào phòng**.
   - Ứng dụng **tự nhận diện** mã phòng không có relay và nối thẳng luôn (không bắt buộc phải chỉnh tab Cài đặt, dù tích sẵn cũng không sao).

### Bước 4 — Kiểm tra ping & tinh chỉnh độ trễ phím

- Trong trận, bấm **F2** để xác nhận hiện **`Ping ... ms (Thẳng), phím trễ ... ms`**.
- Chế độ **Tự chỉnh theo mạng** mặc định giữ sàn **3 khung hình (50 ms)** để chống khựng khi Wi-Fi dao động.
- Nếu cả hai dùng **dây mạng hoặc Wi-Fi 5 GHz rất ổn định** và ping Tailscale < 25 ms, Host có thể vào **F1 → Cài đặt**, bỏ tích *Tự chỉnh theo mạng* và kéo **Độ trễ phím** về **2 khung hình (33 ms)** để bấm nhạy hơn.

---

## Cách 2: Chơi cùng Wi-Fi hoặc dây mạng LAN (không cần Tailscale)

1. Đảm bảo hai máy nối cùng một router Wi-Fi/LAN và cùng dùng chung một file `game.swf` (3.3).
2. Host bật **F1 → Cài đặt → Chỉ nối thẳng — LAN / Tailscale** rồi bấm **Tạo phòng**.
   - Màn chờ sẽ báo màu vàng: `Chưa thấy Tailscale (chỉ có LAN: 192.168.x.x). Chơi cùng Wi-Fi thì được`.
3. Gửi lời mời cho bạn bè và chọn **Dán lời mời và vào phòng**.

---

## Xử lý sự cố nhanh

| Triệu chứng | Nguyên nhân thường gặp | Cách xử lý |
|---|---|---|
| Màn chờ báo *Chưa thấy Tailscale (chỉ có LAN)* | Tailscale chưa chạy hoặc chưa đăng nhập | Chạy `tailscale status` (hoặc mở icon Tailscale ở taskbar), đảm bảo đang *Connected*, rồi **đóng phòng và tạo lại**. |
| Dán lời mời nhưng chờ mãi không nối được | Chưa bấm Accept link Share, hoặc firewall chặn UDP | Kiểm tra `tailscale ping <ip-host>`. Trên Windows, cho phép `bvn-reborn.exe` truy cập UDP trong Windows Defender Firewall (Private & Public networks). |
| Vẫn bị ping cao hoặc `via DERP` trong Tailscale | Đang bật Cloudflare WARP / VPN khác, hoặc cả 2 dính CGNAT cứng | Tắt WARP/VPN khác ở cả hai máy rồi thử `tailscale ping` lại. |
| Muốn quay về chơi Internet thường với người không có Tailscale | Đang để tích *Chỉ nối thẳng* | Bỏ tích **Chỉ nối thẳng — LAN / Tailscale** trong **F1 → Cài đặt**. |

*(Ghi chú: Ứng dụng cũng hỗ trợ dán URL máy chủ `iroh-relay` tự dựng ở mục **Máy trung chuyển riêng** nếu bạn muốn đặt relay tại Việt Nam/Singapore mà không yêu cầu người chơi cài Tailscale.)*

---

## Quick Start (English)

1. Install free **Tailscale** on both computers and sign in with separate accounts ([Windows](https://tailscale.com/download/windows) / Linux `curl -fsSL https://tailscale.com/install.sh | sh && sudo tailscale up`).
2. One player opens https://login.tailscale.com/admin/machines → **`...`** → **Share…** and sends the share link. The friend clicks **Accept**.
3. The **host** opens **F1 → Settings**, checks **Direct only — LAN / Tailscale**, creates a room (confirm the green *Tailscale detected* banner), and sends the invitation.
4. The **guest** copies the whole message and presses **F1 → Paste invitation and join** (relay-free tickets auto-select direct mode).
5. Press **F2** in match to confirm `(Direct)` and low ping. If both computers share the same home router/LAN, skip Tailscale and just enable **Direct only — LAN / Tailscale**.
