# AGENTS.md

Ghi chú cho agent (Claude Code…) khi làm việc trong repo này.

## Quy trình Git

- **Push thẳng lên `main`.** Repo này không dùng PR: commit xong thì đẩy luôn lên `main`
  (ví dụ từ nhánh worktree: `git push origin HEAD:main`). Giữ lịch sử là fast-forward,
  không cần mở Pull Request.
- Commit thì cứ commit bình thường; chỉ cần đảm bảo build pass trước khi push.
