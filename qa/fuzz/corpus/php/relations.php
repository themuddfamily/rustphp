<?php
class Account {
    /** @return array<string, int|null> */
    public function values(?int $count): array {
        return ['count' => $count, 'fallback' => $count ?? 0];
    }
}
