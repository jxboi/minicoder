# Reserved seats

[docs/PEOPLE-AND-LISTS-PLAN.md](../../../../docs/PEOPLE-AND-LISTS-PLAN.md), Phase 5. Start a fresh seeded [Rust-backed browser server](../SKILL.md#browser-with-rust-backend) with an in-memory store. The script makes a *VIP* list with two people, a 5-seat *Gala night* with a waitlist that reserves 2 seats for *VIP* until 20 Dec 18:00, a linked form and three imported sign-ups, through `POST /api/<command>`.

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright MINICODER_SCREENCAST=1 node ui/tests/reserved.browser.cjs http://127.0.0.1:15317 /absolute/path/to/evidence
```

1. **Test form** as Dee Tan (not on *VIP*): waitlisted at number 1, though 2 seats are free.
2. **Test form** as Mei Ling Goh (on *VIP*): confirmed, from a reserved seat.
3. **Events** → *Gala night*: *2 reserved for VIP · 1 used · until 2026-12-20 18:00*; **Reserved seats** shows the list, seats and time.
4. Set **Until** to a past time and **Save**: the line says the seats are now open to everyone, and Dee takes the unused seat (5 of 5, nobody waiting).
5. Keep the light and dark screenshots and the screencast frames. Follow [cleanup](../SKILL.md#cleanup).

The runner releases due reservations on its tick, once per event (`release_due_reservations`); the app does too when it lists events. Store-level checks are in `crates/flow-store/src/waitlist.rs` (`priority_tests`): a VIP seated while a non-member waits, release to the waitlist in order, VIPs first on the waitlist, and the settings' limits.

Recorded in Chrome 159 on macOS with the Rust backend. [Public waits](../../../../docs/media/people-p5-01-public-waits.jpg) · [VIP seated](../../../../docs/media/people-p5-02-vip-seated.jpg) · [Event](../../../../docs/media/people-p5-03-event.jpg) · [Settings](../../../../docs/media/people-p5-04-settings.jpg) · [Released](../../../../docs/media/people-p5-05-released.jpg) · [Dark theme](../../../../docs/media/people-p5-06-dark.jpg) · [Walkthrough](../../../../docs/media/people-p5-walkthrough.mp4)
