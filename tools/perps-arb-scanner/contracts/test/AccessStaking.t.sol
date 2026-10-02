// SPDX-License-Identifier: UNLICENSED
pragma solidity 0.8.30;

import {Test} from "forge-std/Test.sol";
import {AccessStaking, IERC20Like} from "../src/AccessStaking.sol";

contract MockToken {
    mapping(address => uint256) public balanceOf;
    mapping(address => mapping(address => uint256)) public allowance;
    /// Basis points burned on every transfer (fee-on-transfer behaviour).
    uint256 public feeBps;

    function setFee(uint256 bps) external {
        feeBps = bps;
    }

    function mint(address to, uint256 amount) external {
        balanceOf[to] += amount;
    }

    function approve(address spender, uint256 amount) external returns (bool) {
        allowance[msg.sender][spender] = amount;
        return true;
    }

    function transfer(address to, uint256 amount) external returns (bool) {
        _move(msg.sender, to, amount);
        return true;
    }

    function transferFrom(address from, address to, uint256 amount) external returns (bool) {
        allowance[from][msg.sender] -= amount;
        _move(from, to, amount);
        return true;
    }

    function _move(address from, address to, uint256 amount) private {
        balanceOf[from] -= amount;
        balanceOf[to] += amount - amount * feeBps / 10_000;
    }
}

contract AccessStakingTest is Test {
    MockToken access;
    MockToken usdg;
    AccessStaking staking;
    address alice = address(0xA11CE);
    address bob = address(0xB0B);
    address treasury = address(0x7EA);
    uint64 constant COOLDOWN = 7 days;
    uint64 constant PERIOD = 7 days;

    function setUp() public {
        access = new MockToken();
        usdg = new MockToken();
        staking = new AccessStaking(IERC20Like(address(access)), IERC20Like(address(usdg)), COOLDOWN, PERIOD);
        for (uint256 i = 0; i < 2; i++) {
            address who = i == 0 ? alice : bob;
            access.mint(who, 1_000_000 ether);
            vm.prank(who);
            access.approve(address(staking), type(uint256).max);
        }
        usdg.mint(treasury, 10_000_000e6);
        vm.prank(treasury);
        usdg.approve(address(staking), type(uint256).max);
    }

    function _stake(address who, uint256 amount) internal {
        vm.prank(who);
        staking.stake(amount);
    }

    function _pay(uint256 amount) internal {
        vm.prank(treasury);
        staking.notifyRevenue(amount);
    }

    function _claim(address who) internal returns (uint256) {
        vm.prank(who);
        return staking.claim();
    }

    function test_revenue_streams_pro_rata_over_the_period() public {
        _stake(alice, 300 ether);
        _stake(bob, 100 ether);
        _pay(7_000e6);
        vm.warp(block.timestamp + PERIOD);
        assertApproxEqAbs(_claim(alice), 5_250e6, 1, "3/4 of the revenue");
        assertApproxEqAbs(_claim(bob), 1_750e6, 1, "1/4 of the revenue");
        assertEq(_claim(alice), 0, "nothing twice");
    }

    function test_staking_just_before_a_payment_earns_only_the_time_staked() public {
        _stake(alice, 100 ether);
        _pay(7_000e6);
        vm.warp(block.timestamp + PERIOD - 1 days);
        // Bob arrives for the last day with the same stake.
        _stake(bob, 100 ether);
        vm.warp(block.timestamp + 1 days);
        // Alice: 6 days alone (6,000) + half of the last day (500).
        assertApproxEqAbs(_claim(alice), 6_500e6, 1);
        assertApproxEqAbs(_claim(bob), 500e6, 1, "a late staker earns from its arrival only");
    }

    function test_unstaking_stops_access_and_earning_at_once_and_waits_the_cooldown() public {
        _stake(alice, 100 ether);
        _stake(bob, 100 ether);
        _pay(7_000e6);
        vm.warp(block.timestamp + 1 days);
        vm.prank(alice);
        staking.requestUnstake(100 ether);
        uint64 unlockAt = uint64(block.timestamp) + COOLDOWN;
        assertEq(staking.stakeOf(alice), 0, "access tier reads active stake: gone immediately");

        vm.warp(unlockAt - 1);
        vm.prank(alice);
        vm.expectRevert(abi.encodeWithSelector(AccessStaking.CooldownActive.selector, unlockAt));
        staking.withdraw();

        vm.warp(block.timestamp + PERIOD);
        assertApproxEqAbs(_claim(alice), 500e6, 1, "half of day one only");
        assertApproxEqAbs(_claim(bob), 6_500e6, 1);
        vm.prank(alice);
        staking.withdraw();
        assertEq(access.balanceOf(alice), 1_000_000 ether, "principal returned in full");
    }

    function test_cancelling_an_unstake_restores_stake() public {
        _stake(alice, 100 ether);
        vm.startPrank(alice);
        staking.requestUnstake(40 ether);
        staking.cancelUnstake();
        vm.stopPrank();
        assertEq(staking.stakeOf(alice), 100 ether);
        assertEq(staking.totalStaked(), 100 ether);
        vm.prank(alice);
        vm.expectRevert(AccessStaking.NothingPending.selector);
        staking.withdraw();
    }

    function test_revenue_streamed_while_nothing_is_staked_is_carried_not_lost() public {
        _pay(7_000e6);
        vm.warp(block.timestamp + PERIOD); // the whole period passes with no stake
        _stake(alice, 100 ether);
        _pay(7_000e6); // restreams the new payment plus the carried 7,000
        vm.warp(block.timestamp + PERIOD);
        assertApproxEqAbs(_claim(alice), 14_000e6, 1);
    }

    function test_a_new_payment_adds_to_what_is_still_streaming() public {
        _stake(alice, 100 ether);
        _pay(7_000e6);
        vm.warp(block.timestamp + 2 days); // 2,000 streamed, 5,000 left
        _pay(2_000e6); // 7,000 restreamed over a fresh period
        vm.warp(block.timestamp + PERIOD);
        assertApproxEqAbs(_claim(alice), 9_000e6, 2);
    }

    function test_fee_on_transfer_tokens_credit_what_arrived() public {
        access.setFee(100); // 1%
        _stake(alice, 100 ether);
        assertEq(staking.stakeOf(alice), 99 ether);
        assertEq(staking.totalStaked(), access.balanceOf(address(staking)));
    }

    function test_guards() public {
        vm.expectRevert(AccessStaking.SameToken.selector);
        new AccessStaking(IERC20Like(address(access)), IERC20Like(address(access)), COOLDOWN, PERIOD);
        vm.expectRevert(AccessStaking.ZeroPeriod.selector);
        new AccessStaking(IERC20Like(address(access)), IERC20Like(address(usdg)), COOLDOWN, 0);
        vm.prank(alice);
        vm.expectRevert(AccessStaking.ZeroAmount.selector);
        staking.stake(0);
        _stake(alice, 1 ether);
        vm.prank(alice);
        vm.expectRevert(abi.encodeWithSelector(AccessStaking.InsufficientStake.selector, 2 ether, 1 ether));
        staking.requestUnstake(2 ether);
    }

    /// Whatever the order of stakes, unstakes and payments, the contract never
    /// owes more revenue than it received.
    function testFuzz_claims_never_exceed_revenue(uint96 a, uint96 b, uint32 gap, uint64 paid) public {
        uint256 stakeA = bound(a, 1, 1_000_000 ether);
        uint256 stakeB = bound(b, 1, 1_000_000 ether);
        uint256 revenue = bound(paid, 1, 1_000_000e6);
        uint256 wait = bound(gap, 0, 3 * PERIOD);
        _stake(alice, stakeA);
        _pay(revenue);
        vm.warp(block.timestamp + wait);
        _stake(bob, stakeB);
        vm.prank(alice);
        staking.requestUnstake(stakeA);
        _pay(revenue);
        vm.warp(block.timestamp + 2 * PERIOD);
        uint256 claimed = _claim(alice) + _claim(bob);
        assertLe(claimed, 2 * revenue, "never pays out more than it received");
        assertLe(usdg.balanceOf(address(staking)) + claimed, 2 * revenue);
        // Bob was staked for the whole second period: the second payment is fully streamed.
        assertGe(claimed + 2, revenue, "a fully streamed payment is paid out, less rounding");
    }
}
