-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): a person or an agent holds at most one LIVE seat per team.
-- The member list is replaced as a whole (`PUT …/catalog/teams/{slug}/members`); the API refuses a list
-- that names a member twice, and these indexes keep that true for every writer. Closed seats
-- (`active_during` with an upper bound) are history and may repeat.

CREATE UNIQUE INDEX team_members_one_live_person ON team_members (team_id, person_id)
  WHERE person_id IS NOT NULL AND upper_inf(active_during);
CREATE UNIQUE INDEX team_members_one_live_agent ON team_members (team_id, agent_profile_id)
  WHERE agent_profile_id IS NOT NULL AND upper_inf(active_during);
