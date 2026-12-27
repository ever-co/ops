-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): an instance's name is unique
-- within its org among the instances that live (case-insensitive), so two renames at once cannot both take it.

CREATE UNIQUE INDEX agent_instances_display_name_key ON agent_instances (org_id, lower(display_name))
  WHERE display_name IS NOT NULL AND state NOT IN ('destroyed','failed');
