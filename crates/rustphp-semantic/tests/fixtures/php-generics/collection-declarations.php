<?php
namespace Doctrine\Common\Collections;
/**
 * @template TKey
 * @template TValue
 */
interface Collection {}
/**
 * @template TKey
 * @template TValue
 * @implements Collection<TKey, TValue>
 */
class ArrayCollection implements Collection {}

namespace Illuminate\Support;
/**
 * @template TKey
 * @template TValue
 */
class Collection {}

namespace Illuminate\Database\Eloquent;
/**
 * @template TKey
 * @template TModel
 * @extends \Illuminate\Support\Collection<TKey, TModel>
 */
class Collection extends \Illuminate\Support\Collection {}

namespace Other;
/** @template TKey @template TValue */
class Collection {}
