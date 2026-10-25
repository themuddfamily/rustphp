<?php
// enable: PhpMissingDocCommentInspection
namespace App\Docs;

use InvalidArgumentException;

/**
 * Documented.
 *
 * @template T
 */
class Repository
{
    /**
     * @param int $id
     * @param string $nmae
     * @return T|null
     */
    public function find(int $id, string $name)
    {
        return null;
    }

    /**
     * @param Missing $value
     * @return
     */
    public function store($value): void
    {
        throw new \Exception('checked');
    }

    /**
     * @throws \Exception
     */
    public function documented(): void
    {
        throw new \Exception('declared');
    }

    /**
     * Runtime exceptions are unchecked.
     */
    public function unchecked(): void
    {
        throw new InvalidArgumentException('unchecked');
    }

    /**
     * Caught locally.
     */
    public function caught(): void
    {
        try {
            throw new \Exception('caught');
        } catch (\Exception $e) {
        }
    }

    public function undocumented(): void
    {
    }

    private function hidden(): void
    {
    }
}
