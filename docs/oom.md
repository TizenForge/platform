# Low memory behavior

The Samsung daemon `resourced` ends apps when the memory of the TV is low. It takes the highest `oom_score_adj` first, then the largest process. Its first pass skips the scores 100 to 229.

| App in the background | Score |
|------|-------|
| Normal app | 300, and up to 600 as other apps go to the background |
| Favorite in `/etc/resourced/proc.conf`, for example `com.samsung.tv.csfs` | 270 to 288 |
| TizenForge app with a window | 200 in most cases |

The Home role gives no protection. Samsung Home has a lower score only because its fixed ID is in the favorite list.

## TizenForge apps

A covered TizenForge app usually keeps the foreground score of 200, because `tizenforge-window` does not call `aul_app_group_set_window`. AMD sends the background signal to `resourced` only for an app with a window ID. For these apps, `appgroup_info` shows `win id : 0` and `fg group : true`.

This keeps the launcher in memory, but it also keeps every other covered TizenForge app in memory. An app that is already covered when `resourced` starts can get a higher score. On the S90C, `resourced` started about 87 seconds after the boot, and Startup had a score of 480. The TV can end Startup without harm, because the Home key service opens the chosen Home app directly.

Do not add the call to `aul_app_group_set_window` alone, because the launcher then gets the score of a normal app. First add the chosen Home app to `[OOM_FIXED_APPS]` or to the favorites in `proc.conf`, for example with a bind mount. This was not tested.

The scores were measured on the S90C on 2026-12-22. The rules come from the decompiled `resourced` and AMD.
