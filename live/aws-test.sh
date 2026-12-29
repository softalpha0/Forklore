#!/usr/bin/env bash
# Runs aws.sh against moto, a stand-in for AWS on this computer: no call leaves it, and no account is
# needed. There is another project in the same make-believe account, and nothing of it may change.
#   pip install 'moto[server]'
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
port=5599
export AWS_ENDPOINT_URL=http://127.0.0.1:$port AWS_ACCESS_KEY_ID=none AWS_SECRET_ACCESS_KEY=none
export AWS_REGION=us-east-1 AWS_DEFAULT_REGION=us-east-1 AWS_PAGER="" AWS_EC2_METADATA_DISABLED=true
unset AWS_PROFILE AWS_SESSION_TOKEN
fail() { echo "WRONG: $*" >&2; exit 1; }
cat > "$work/images.json" <<T
[{"ami_id": "ami-00000000000026040", "name": "ubuntu/images/hvm-ssd-gp3/ubuntu-resolute-26.04-amd64-server-20261201",
  "description": "Ubuntu 26.04", "owner_id": "099720109477", "public": true, "virtualization_type": "hvm", "architecture": "x86_64",
  "state": "available", "platform": null, "image_type": "machine", "hypervisor": "xen", "root_device_name": "/dev/sda1",
  "root_device_type": "ebs", "sriov": "simple", "creation_date": "2026-12-01T00:00:00.000Z"}]
T
MOTO_AMIS_PATH=$work/images.json moto_server -p $port > "$work/moto.log" 2>&1 &
moto=$!
trap 'kill $moto; rm -r "$work"' EXIT
for _ in $(seq 100); do curl -s -o /dev/null $AWS_ENDPOINT_URL && break; sleep 0.2; done

# What moto does not know yet: that this server can have machines in it.
real=$(command -v aws)
mkdir "$work/bin"
cat > "$work/bin/aws" <<T
#!/usr/bin/env bash
if [ "\$2" = describe-instance-types ]; then echo "\${NESTED:-True}"; exit; fi
printf '%s\n' "\$*" >> "$work/calls"
exec "$real" "\$@"
T
chmod +x "$work/bin/aws"
export PATH=$work/bin:$PATH

# The other project: a server in the account's default network, one in a network of its own, a key and a budget.
other=$(aws ec2 create-vpc --cidr-block 192.168.77.0/24 --query Vpc.VpcId --output text)
net=$(aws ec2 create-subnet --vpc-id "$other" --cidr-block 192.168.77.0/24 --query Subnet.SubnetId --output text)
aws ec2 create-key-pair --key-name other >/dev/null
for where in "" "--subnet-id $net"; do
    # shellcheck disable=SC2086
    aws ec2 run-instances --image-id ami-00000000000026040 --instance-type m7i-flex.large --key-name other $where \
        --tag-specifications 'ResourceType=instance,Tags=[{Key=project,Value=other}]' >/dev/null
done
aws budgets create-budget --account-id 123456789012 --budget '{"BudgetName": "other", "BudgetType": "COST",
    "BudgetLimit": {"Amount": "5", "Unit": "USD"}, "TimeUnit": "MONTHLY"}'
kinds="instances volumes key-pairs security-groups subnets route-tables internet-gateways vpcs network-interfaces"
account() {
    for kind in $kinds; do aws ec2 "describe-$kind" --output json > "$work/$kind.now" & done
    aws budgets describe-budgets --account-id 123456789012 --query 'Budgets[].BudgetName' --output json
    # shellcheck disable=SC2046  # every one of them but moto
    wait $(jobs -p | grep -vx "$moto")
    for kind in $kinds; do jq -S . "$work/$kind.now"; done
}
account > "$work/before"

ssh-keygen -q -t ed25519 -N "" -C test -f "$work/key"
KEY=$(cat "$work/key.pub")
export KEY EMAIL=someone@example.com
NESTED=False "$here/aws.sh" create <<<yes && fail "made without nested virtualization"
KEY="-----BEGIN OPENSSH PRIVATE KEY-----" "$here/aws.sh" create <<<yes && fail "took a private key"
"$here/aws.sh" create <<<no && fail "made without a yes"
grep -q "nothing of Forklore" <<<"$("$here/aws.sh" show)" || fail "something was made too early"

"$here/aws.sh" create <<<yes
"$here/aws.sh" create <<<yes && fail "made twice"
query() { aws ec2 describe-instances --filters Name=tag:project,Values=forklore --query "Reservations[].Instances[].$1" --output text; }
[ "$(query InstanceType)" = m7i-flex.large ] || fail "another kind of server"
[ "$(query InstanceId | wc -w)" = 1 ] || fail "not one server"
[ "$(aws ec2 describe-security-groups --filters Name=tag:project,Values=forklore \
    --query 'SecurityGroups[].IpPermissions[].[FromPort,ToPort]' --output text | sort -n | tr '\t\n' '  ')" = "22 22 80 80 443 443 " ] ||
    fail "other ports are open"
[ "$(aws ec2 describe-volumes --filters Name=tag:project,Values=forklore --query 'Volumes[].[Size,VolumeType]' --output text)" = $'60\tgp3' ] ||
    fail "another disk"
[ "$(aws ec2 describe-instance-attribute --instance-id "$(query InstanceId)" --attribute instanceInitiatedShutdownBehavior \
    --query InstanceInitiatedShutdownBehavior.Value --output text)" = stop ] || fail "it would be deleted when it switches itself off"
first=$(aws ec2 describe-instance-attribute --instance-id "$(query InstanceId)" --attribute userData --query UserData.Value --output text)
grep -q 'OnCalendar=2027-01-18 12:00:00 UTC' <<<"$(base64 -d <<<"$first")" || fail "it does not know when to switch itself off"
grep -q -- '--cpu-options NestedVirtualization=enabled' "$work/calls" || fail "no nested virtualization"
alerts=$(aws budgets describe-notifications-for-budget --account-id 123456789012 --budget-name forklore \
    --query 'Notifications[].Threshold' --output text | tr '\t' '\n' | sort -n | tr '\n' ' ')
[[ $alerts =~ ^30(\.0)?\ 55(\.0)?\ $ ]] || fail "other budget alerts"

"$here/aws.sh" delete <<<no && fail "deleted without a yes"
"$here/aws.sh" delete <<<yes
grep -q "nothing of Forklore" <<<"$("$here/aws.sh" show)" || fail "something is left"
# A deleted server is listed for a while, with nothing of its own any more.
account | sed 's/^/ /' > "$work/after.all"
ours=$(query InstanceId)
python3 - "$work/before" "$work/after.all" "$ours" <<'P'
import json, sys
def read(path):
    text, found, at = open(path).read(), [], 0
    decoder = json.JSONDecoder()
    while text[at:].strip():
        at += len(text[at:]) - len(text[at:].lstrip())
        one, at = decoder.raw_decode(text, at)
        found.append(one)
    return found
before, after = read(sys.argv[1]), read(sys.argv[2])
after[1]["Reservations"] = [r for r in after[1]["Reservations"] if r["Instances"][0]["InstanceId"] != sys.argv[3]]
wrong = 0
for a, b in zip(before, after):
    if isinstance(a, dict):
        (a,), (b,) = a.values(), b.values()
    for one in [one for one in a if one not in b]:
        wrong += print("changed or gone:", json.dumps(one)) or 1
    for one in [one for one in b if one not in a]:
        wrong += print("new, or as it is now:", json.dumps(one)) or 1
if wrong:
    sys.exit("WRONG: the other project is not as it was")
P
echo "ok: made, shown and deleted, and the other project is as it was"
