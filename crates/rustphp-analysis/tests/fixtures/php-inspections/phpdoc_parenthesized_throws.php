<?php
namespace Fixture;

use Exception as RootException;

class BusinessException extends RootException {}

/** Existing description. */
function needsThrows(): void {
    throw (new BusinessException('broken'));
}

/** @throws BusinessException */
function documented(): void {
    throw ((new BusinessException('handled')));
}

function caught(): void {
    try {
        throw (new BusinessException('caught'));
    } catch (RootException) {
    }
}

function dynamic(\Throwable $error): void {
    throw $error;
}

function unchecked(): void {
    throw (new \RuntimeException('unchecked'));
}

function outer(): void {
    $later = static function (): void {
        throw new BusinessException('later');
    };
    $later();
}
