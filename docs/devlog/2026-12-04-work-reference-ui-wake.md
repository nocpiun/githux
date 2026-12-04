# 工作项引用在前台发布查询结果

`e281f46` 的 Linux CI 在 PR 评审正文的引用导航测试中报告跨线程唤醒。`Shell::open_work_reference` 在 GPUI 前台任务中直接等待 Tokio `JoinHandle`。查询若在首次轮询后完成，`githux-network` 线程会用该 waker 调用 GPUI `TestScheduler::schedule_local`。查询先完成时，首次轮询直接取得结果，因此旧测试偶发失败。[Linux CI 日志](https://github.com/nocpiun/githux/actions/runs/47271265767/job/144834257565)

Shell 沿用 PR Conversation 的结果检查方式。前台任务用空 waker 检查 Tokio 结果，仍在途时交由 GPUI 的计时器唤醒。请求的取消令牌和前台任务仍归原标签的在途激活持有。成功与失败都经过原标签和账户复核，成功时按原有规则处理 `no-store` 并打开对应详情。[工作项引用契约](../content-reader.md#issue-和-pr-引用)

GPUI 组合测试从真实 PR 评审正文点击 `#610`，确认仍在原页面并显示加载后释放合成响应。测试继续覆盖无门闩的跨仓库 Issue 响应、原生 PR 标签复用、错误重试、合并重复点击和切换账户取消，并检查 `no-store` 结果在关闭目标标签后重新查询，以及切走原标签会结束在途查询。[组合测试](../../src/app/pages/reading_detail_tests.rs)

Windows 上只修改门闩 fixture、保留原直接等待路径时，精确筛选测试复现 `wake_join` 到 `schedule_local` 的错误。验证记录 `9e22ef44-3258-4c30-b45d-a26a486935de` 的槽位等待为 0.18 秒，命令运行 318 秒，包含首次编译。

修复后的 `cargo test --locked --bin githux -- app::pages::tests::reading_detail_tests:: work_reference` 通过 17 项，包含同一导航回归和阅读页组合测试。验证记录 `bb20919e-34c9-4060-93c6-5d108e03dc4e` 的槽位等待为 0.17 秒，命令运行 79 秒。`cargo fmt --all -- --check` 通过，记录为 `b36c272f-adc2-4721-aa03-d39122c25181`。原生窗口验收由负责人在 main 统一进行。
