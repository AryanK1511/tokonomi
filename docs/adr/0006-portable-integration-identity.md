# Keep Tool identity independent of local readers

Old stores and a mixed-version fleet can contain Tools that have no reader on the current Machine. Persist validated wire IDs, keep the original names and hashes, and separate the local registry from authenticated display metadata. The Hub uses inventory for names and policy selection only. New readers require an application release, and custom definitions can only map JSONL fields selected by the user.
