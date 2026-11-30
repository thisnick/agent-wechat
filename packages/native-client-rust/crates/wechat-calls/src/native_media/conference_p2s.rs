//! Freezes of members whose report was not the one sent.
use std::collections::BTreeMap;
use wechat_protocol::calls::video_packet::VideoP2sReport;

/// An older unsent freeze is dropped, so that a late report does not describe the past as now.
const MAX_AGE_INTERVALS: u64 = 10;

/// Each interval sends one member's report, but every member's freeze figures restart. A freeze
/// is in only one interval's figures, so those of the members not sent are kept for their next
/// report.
#[derive(Default)]
pub(super) struct UnsentFreezes {
    interval: u64,
    /// Reports with a freeze and their intervals, by member ID and the generation of the
    /// member's stream, which changes when the member rejoins.
    members: BTreeMap<(u32, u32), Vec<(u64, VideoP2sReport)>>,
}

impl UnsentFreezes {
    pub(super) fn next_interval(&mut self) {
        self.interval += 1;
        let interval = self.interval;
        self.members.retain(|_, unsent| {
            unsent.retain(|(since, _)| interval - since <= MAX_AGE_INTERVALS);
            !unsent.is_empty()
        });
    }

    /// Add the member's unsent freezes to `report`, and keep them until [`Self::clear`].
    ///
    /// The counts add up. The ratios are the highest of the intervals, because each is a share
    /// of its own interval.
    pub(super) fn add_to(&mut self, report: &mut VideoP2sReport, generation: u32) {
        let key = (report.remote_member_id, generation);
        let own = *report;
        for (_, unsent) in self.members.get(&key).into_iter().flatten() {
            report.light_freeze_cnt += unsent.light_freeze_cnt;
            report.heavy_freeze_cnt += unsent.heavy_freeze_cnt;
            report.light_freeze_time_ratio = report
                .light_freeze_time_ratio
                .max(unsent.light_freeze_time_ratio);
            report.heavy_freeze_time_ratio = report
                .heavy_freeze_time_ratio
                .max(unsent.heavy_freeze_time_ratio);
        }
        if own.light_freeze_cnt > 0 || own.heavy_freeze_cnt > 0 {
            self.members
                .entry(key)
                .or_default()
                .push((self.interval, own));
        }
    }

    /// Forget the member's freezes, which were sent.
    pub(super) fn clear(&mut self, member_id: u32) {
        self.members.retain(|(member, _), _| *member != member_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_protocol::calls::video_qos::VideoP2sAccumulator;

    type Figures = [(u32, u32); 2];

    /// Run one interval in which a member has these light and heavy counts and ratios.
    fn interval(
        unsent: &mut UnsentFreezes,
        (member, generation): (u16, u32),
        [light, heavy]: Figures,
    ) -> Figures {
        unsent.next_interval();
        let mut report = VideoP2sAccumulator::new(0).snapshot(member, 1, 1, 0x1d, 1000);
        (report.light_freeze_cnt, report.light_freeze_time_ratio) = light;
        (report.heavy_freeze_cnt, report.heavy_freeze_time_ratio) = heavy;
        unsent.add_to(&mut report, generation);
        [
            (report.light_freeze_cnt, report.light_freeze_time_ratio),
            (report.heavy_freeze_cnt, report.heavy_freeze_time_ratio),
        ]
    }

    const NONE: Figures = [(0, 0), (0, 0)];

    #[test]
    fn unsent_freezes_join_the_members_next_report_once() {
        let mut unsent = UnsentFreezes::default();
        let first = interval(&mut unsent, (1, 1), [(1, 25), (0, 0)]);
        assert_eq!(first, [(1, 25), (0, 0)]);
        let second = interval(&mut unsent, (1, 1), [(2, 50), (1, 80)]);
        assert_eq!(second, [(3, 50), (1, 80)]);
        // Also after intervals without video.
        unsent.next_interval();
        let third = interval(&mut unsent, (1, 1), [(0, 0), (1, 60)]);
        assert_eq!(third, [(3, 50), (2, 80)]);
        unsent.clear(1);
        assert_eq!(interval(&mut unsent, (1, 1), NONE), NONE);
    }

    #[test]
    fn freezes_stay_with_their_member_and_stream() {
        let mut unsent = UnsentFreezes::default();
        interval(&mut unsent, (1, 1), [(0, 0), (1, 70)]);
        interval(&mut unsent, (2, 1), [(1, 30), (0, 0)]);
        assert_eq!(interval(&mut unsent, (1, 2), NONE), NONE);
        unsent.clear(1);
        assert_eq!(interval(&mut unsent, (1, 1), NONE), NONE);
        assert_eq!(interval(&mut unsent, (2, 1), NONE), [(1, 30), (0, 0)]);
    }

    #[test]
    fn only_old_freezes_are_dropped() {
        let mut unsent = UnsentFreezes::default();
        interval(&mut unsent, (1, 1), [(0, 0), (1, 70)]);
        for _ in 1..MAX_AGE_INTERVALS {
            assert_eq!(interval(&mut unsent, (1, 1), NONE), [(0, 0), (1, 70)]);
        }
        let newer = interval(&mut unsent, (1, 1), [(0, 0), (1, 40)]);
        assert_eq!(newer, [(0, 0), (2, 70)]);
        assert_eq!(interval(&mut unsent, (1, 1), NONE), [(0, 0), (1, 40)]);
        for _ in 0..MAX_AGE_INTERVALS {
            unsent.next_interval();
        }
        assert!(unsent.members.is_empty());
    }
}
