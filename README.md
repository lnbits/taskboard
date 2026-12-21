# Taskboard

Rust WASM migration of [LNbits Scrum](https://github.com/lnbits/scrum/tree/c6ecec0). Use an isolated LNbits instance and FakeWallet during review. Existing Python databases are outside this migration.

## Boards and tasks

Create a board, choose a Lightning wallet and set public permissions. The board link is a bearer link. Anyone who knows it can read the board, including task notes, rewards and assignees. Keep private information out of public fields.

- Grant task creation, assignment, stage and note edits, and deletion separately. All four are off by default. A visitor cannot set a reward, approve payment or mark a task complete.
- Share the board link or QR. The public view has three columns and a web app manifest. Drag a task between columns or edit its stage on touch screens. The board refreshes every five seconds when visible and idle. Stale edits require a refresh.
- Use the management page to search, sort, filter by board and export the current page as CSV. Pausing a board suspends its public page. Deleting a board clears its tasks in batches, preserving the payment attempt ledger.
- Move a task to **Done** before approving completion. Unrewarded tasks use **Complete**. Rewarded tasks require a Lightning address or LNURL-pay string in the assignee field.

## Reward safety

Check the wallet, recipient and amount in the approval prompt. Independently verify the address when public assignment is enabled. Taskboard uses the authenticated payment permission only. No public payment route, scheduled payment or background spending grant is needed.

The extension fetches the invoice without paying, validates the amount and expiry, then records the invoice hash and locks the task in one transaction. Duplicate invoices cannot be used for other rewards on the same account. A confirmed failure allows a fresh invoice only after a new owner approval.

Use **Reconcile** after a lost response or pending payment. Taskboard checks for a matching tagged outgoing payment in the original wallet, refreshes the payment, and verifies its hash and amount. Reconciliation never sends money. Missing or ambiguous evidence leaves the task locked. Check the original wallet and funding source manually and avoid sending the reward again. A board with an unresolved payment cannot be removed.

## Build and verification

Use Rust 1.96.1, Node.js 24, Python 3.12 and a separate checkout of [LNbits dev at 65ac92cb](https://github.com/lnbits/lnbits/commit/65ac92cb83845e841560c122f2f4f53720c8f9ae).

    export LNBITS_CORE_PATH=/absolute/path/to/lnbits
    (cd "$LNBITS_CORE_PATH" && uv sync --locked && npm ci --ignore-scripts && npx playwright install chromium)
    rustup target add wasm32-wasip2
    make check
    make test-integration PYTHON="$LNBITS_CORE_PATH/.venv/bin/python"
    (cd dist && shasum -a 256 -c SHA256SUMS)

The verify job runs formatting, Clippy on native and WASM targets, unit and documentation tests, component compilation, installer checks, activation, reactivation, API tests and Chromium checks in the real LNbits wrapper at desktop and mobile widths. Set SCREENSHOTS=1 for local screenshots in dist. The test server uses disposable SQLite data and FakeWallet. LNURL responses and selected failure paths are simulated. No live provider or real funds are required. The installer ZIP is in dist.

The original Scrum icon and license are preserved. The host harness and bridge adapt code from LNbits offlinepos and twentyone. See LICENSE, LICENSE.offlinepos and LICENSE.twentyone.
