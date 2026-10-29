<?php
namespace Demo\Attributes;

#[\Attribute(\Attribute::TARGET_CLASS)]
class Entity {}

#[\Attribute(\Attribute::TARGET_METHOD | \Attribute::TARGET_FUNCTION)]
class Route {}

#[\Attribute(\Attribute::TARGET_PROPERTY | \Attribute::TARGET_PARAMETER)]
class Field {}

#[\Attribute]
class Anywhere {}

#[\Attribute(flags: dynamicMask())]
class UnknownTarget {}

class Regular {}

#[OtherMarker]
class UnresolvedMarker {}
