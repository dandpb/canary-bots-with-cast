<?php
// Minimal MyAAC boundary for the isolated login.php HTTP contract. No real accounts or DB.
namespace MyAAC\Models;

define('SYSTEM', __DIR__ . '/');
$config = ['lua' => [
	'gameProtocolPort' => 7172, 'ip' => '127.0.0.1',
	'serverName' => 'Test world', 'worldType' => 'pvp',
]];

final class Player
{
	private const NAMES = [
		1 => 'Zed', 2 => 'Ada', 3 => 'Cast', 4 => 'Live', 5 => 'Both',
		6 => 'Deleted', 7 => 'Inactive SQL bot', 8 => 'Closed SQL stream',
	];

	private function __construct(private array $ids) {}

	public static function whereIn(string $field, array $ids): self
	{
		if ($field !== 'id') {
			throw new \RuntimeException('Expected player GUIDs');
		}
		return new self($ids);
	}

	public static function where(callable $legacyQuery): self
	{
		// Represents the old SQL directory, including stale/inactive entries.
		return new self([7, 8, 6]);
	}

	public function notDeleted(): self
	{
		$this->ids = array_diff($this->ids, [6]);
		return $this;
	}

	public function selectRaw(string $columns): self
	{
		return $this;
	}

	public function orderBy(string $column): self
	{
		if ($column === 'name') {
			usort($this->ids, fn($a, $b) => self::NAMES[$a] <=> self::NAMES[$b]);
		}
		return $this;
	}

	public function get(): iterable
	{
		foreach ($this->ids as $id) {
			yield (object) [
				'name' => self::NAMES[$id], 'level' => 12, 'sex' => 1, 'vocation_name' => 'Monk',
				'looktype' => 1, 'lookhead' => 1, 'lookbody' => 2, 'looklegs' => 3,
				'lookfeet' => 4, 'lookaddons' => 0,
			];
		}
	}
}
