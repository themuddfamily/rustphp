<?php
namespace Depth;
class Checked extends \Exception {}
/** @throws Checked */
function leaf(): void { throw new Checked(); }
function one(): void { leaf(); }
function two(): void { one(); }
function three(): void { two(); }
function direct(): void { throw new Checked(); }
