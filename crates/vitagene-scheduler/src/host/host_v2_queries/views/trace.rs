use super::*;

impl HostCore {
    pub(crate) fn query_trace_v2(
        &self,
        query: &GetTraceV2QueryV1,
    ) -> Result<TracePageV2, SimV2ErrorV1> {
        let Some(subscription) = self
            .trace_subscriptions
            .get(&query.subscription_id.as_u64())
        else {
            return Err(qerr(
                SimErrorCode::NotFound,
                false,
                "unknown trace subscription",
            ));
        };
        let after_sequence = match &query.page.cursor {
            Some(cursor) => {
                self.parse_cursor_header(
                    cursor,
                    TRACE_V2_CURSOR_MAGIC,
                    TRACE_V2_CURSOR_LEN,
                    "trace-v2",
                )?;
                let stored_subscription = read_cursor_u64(cursor, 44)?;
                let stored_after = read_cursor_u64(cursor, 52)?;
                if stored_subscription != query.subscription_id.as_u64() {
                    return Err(qerr(
                        SimErrorCode::StaleSnapshot,
                        true,
                        "trace-v2 cursor does not match the subscription",
                    ));
                }
                stored_after
            }
            None => 0,
        };
        let limit =
            (query.page.limit as usize).min(vitagene_protocol::sim::SIM_MAX_PAGE_LIMIT as usize);
        self.charge_query_work_v2((subscription.v2_ring.len() as u64).max(1))?;
        let mut iter = subscription
            .v2_ring
            .iter()
            .filter(|entry| entry.sequence > after_sequence);
        let mut entries = Vec::new();
        for entry in iter.by_ref().take(limit) {
            self.charge_query_work_v2(1)?;
            entries.push(entry.clone());
        }
        let has_more = iter.next().is_some();
        let next_cursor = if has_more {
            entries.last().map(|last| {
                let mut cursor = self.cursor_prefix(TRACE_V2_CURSOR_MAGIC);
                cursor.extend_from_slice(&query.subscription_id.as_u64().to_le_bytes());
                cursor.extend_from_slice(&last.sequence.to_le_bytes());
                cursor
            })
        } else {
            None
        };
        let page = TracePageV2 {
            subscription_id: query.subscription_id,
            world_epoch: self.world_epoch,
            branch_id: self.branch_id,
            capacity: subscription.capacity,
            dropped_count: subscription.dropped_count,
            entries,
            next_cursor,
        };
        page.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid TracePageV2: {error}"),
            )
        })?;
        Ok(page)
    }
}
