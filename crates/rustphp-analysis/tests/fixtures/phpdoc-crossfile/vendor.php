<?php
namespace Vendor;

/** @throws \App\Checked */
function dangerous(): void {
    throw new \App\Checked();
}
