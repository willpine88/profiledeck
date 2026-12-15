# ProfileDeck

© Duy Thông

ProfileDeck là ứng dụng Windows x64 viết bằng Rust. [Native Shell](https://nsh.dev/) vẽ thanh công cụ bằng Direct2D; Win32 quản lý các cửa sổ thật của Edge và Chrome.

## Sử dụng

1. Tải `ProfileDeck-windows-x64.exe` từ [GitHub Releases](https://github.com/willpine88/profiledeck/releases) và đặt tệp trong thư mục mà tài khoản Windows của bạn có quyền ghi.
2. Bấm **Edge / Chrome** rồi chọn profile đang có trên máy. ProfileDeck đọc danh sách từ `Local State` dưới thư mục `User Data` mặc định của từng trình duyệt. Nó không sao chép cookie, không tạo bản sao profile và không yêu cầu đăng nhập lại.
3. Chọn ô **1–6**, dùng **+** để thêm một cửa sổ hoặc chọn bố cục **1 / 2 / 4 / 6**. Dùng **Search** để tìm trên Bing trong trình duyệt đang chọn.
4. Trong **Settings**, bạn có thể làm mới danh sách, tách ô đang chọn khỏi ProfileDeck hoặc kiểm tra cập nhật. Khi thoát ProfileDeck, các cửa sổ đã ghim được trả về desktop.

Nếu trình duyệt chưa có profile, hãy mở Edge/Chrome và hoàn tất thiết lập lần đầu. Hãy chạy ProfileDeck và trình duyệt dưới cùng tài khoản Windows mà không dùng **Run as administrator**. Việc ghim cửa sổ phụ thuộc vào phiên bản trình duyệt và cách Windows xử lý các cửa sổ khác tiến trình.

## Cập nhật và build

ProfileDeck kiểm tra bản phát hành ổn định khi khởi động và mỗi bốn giờ. Khi có phiên bản mới, mở **Settings → Download v<version>**. Ứng dụng tải tệp vào thư mục Downloads của Windows, kiểm tra kích thước và SHA-256 do GitHub công bố, rồi mở File Explorer và chọn tệp (ví dụ `ProfileDeck-v0.2.4-windows-x64.exe`). Hãy đóng ProfileDeck rồi tự mở tệp vừa tải. Ứng dụng không thay thế tệp đang chạy và không tự khởi động bản mới.

Trên Windows, cài Rust stable (tối thiểu 1.97), Visual Studio Build Tools với **Desktop development with C++** và Windows SDK:

```powershell
rustup target add x86_64-pc-windows-msvc
cargo test --locked --target x86_64-pc-windows-msvc
cargo build --locked --release --target x86_64-pc-windows-msvc
```

Tệp portable nằm tại `target/x86_64-pc-windows-msvc/release/profiledeck.exe`. Workflow **Build Windows x64** đính kèm tệp build trên PR và phát hành tệp có tên `ProfileDeck-windows-x64.exe` khi đẩy tag `v<version>` trùng với phiên bản trong `Cargo.toml`.
