<?php
$result = $builder->select('id')->where('active', true)->orderBy('created_at')->get();
$short = $service?->first()->second();
$nested = $outer->first($inner->alpha()->beta())->second();
